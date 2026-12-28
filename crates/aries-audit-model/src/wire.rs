//! The only wire projection. Never serialize ModelRequest, provider history,
//! a core report, a path, or any model-supplied string into the next turn.
use aries_audit_runtime::{Claim, Decision, ModelRequest, Phase};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Config, Failure, Protocol};

const DEEPSEEK: &str = "https://api.deepseek.com/chat/completions";

const INSTRUCTIONS: &str = "Return one JSON object only. In phase started return {\"action\":\"request-quality-check\"}. In phase check-completed return {\"action\":\"conclude\",\"claim\":X}, where X is the string \"issues-found\" if findings > 0, else \"incomplete\" if complete is false, else \"clean\". No other fields, tools or prose.";

pub(crate) fn request(config: &Config, request: &ModelRequest<'_>) -> Value {
    let model = config.model.as_str();
    let limit = config.max_output_tokens;
    let state = json!({
        "phase": request.phase.as_str(),
        "observation": request.observation.map(|qa| json!({
            "complete": qa.complete, "findings": qa.findings,
            "files_checked": qa.files_checked, "files_skipped": qa.files_skipped, "errors": qa.errors
        }))
    }).to_string();
    match config.protocol {
        Protocol::Responses => json!({
            "model":model, "stream":true, "store":false, "max_output_tokens":limit,
            "instructions":INSTRUCTIONS, "input":state,
            "text":{"format":{"type":"json_schema", "name":"qa_decision", "strict":true,
                "schema":schema(request.phase)}}
        }),
        Protocol::Chat => {
            let mut body = json!({
                "model":model, "stream":true, "stream_options":{"include_usage":true}, "max_tokens":limit,
                "messages":[{"role":"system","content":INSTRUCTIONS},{"role":"user","content":state}]
            });
            // Do not infer vendor extensions from a model name or hostname suffix.
            if config.endpoint.as_str() == DEEPSEEK && model == "deepseek-flash" {
                body["thinking"] = json!({"type":"disabled"});
                body["response_format"] = json!({"type":"json_object"});
            }
            body
        }
    }
}

fn schema(phase: Phase) -> Value {
    if phase == Phase::Started {
        json!({"type":"object", "additionalProperties":false, "required":["action"],
            "properties":{"action":{"type":"string","enum":["request-quality-check"]}}})
    } else {
        json!({"type":"object", "additionalProperties":false, "required":["action","claim"],
            "properties":{"action":{"type":"string","enum":["conclude"]},
                "claim":{"type":"string","enum":["clean","issues-found","incomplete"]}}})
    }
}

// Deserialize directly from the text, not via Value: repeated fields must be
// rejected, not silently resolved by overwriting an earlier value.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
enum Proposal {
    RequestQualityCheck {},
    Conclude { claim: String },
}

pub(crate) fn decision(text: &str) -> Result<Decision, Failure> {
    // serde can also deserialize structs from positional sequences.
    if !text.trim_start().starts_with('{') {
        return Err(Failure::InvalidDecision);
    }
    match serde_json::from_str(text).map_err(|_| Failure::InvalidDecision)? {
        Proposal::RequestQualityCheck {} => Ok(Decision::RequestQualityCheck {
            target_override: None,
        }),
        Proposal::Conclude { claim } => Ok(Decision::Conclude {
            claim: match claim.as_str() {
                "clean" => Claim::Clean,
                "issues-found" => Claim::IssuesFound,
                "incomplete" => Claim::Incomplete,
                _ => return Err(Failure::InvalidDecision),
            },
            summary: String::new(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aries_audit_runtime::Observation;

    #[test]
    fn both_envelopes_use_the_same_minimal_projection() {
        let request = ModelRequest {
            step: 2,
            max_steps: 2,
            phase: Phase::CheckCompleted,
            target_root: "private-path",
            notes: &["private-note".into()],
            observation: Some(&Observation {
                outcome: "private-outcome",
                complete: false,
                findings: 3,
                files_checked: 2,
                files_skipped: 1,
                errors: 1,
            }),
        };
        let payload = |provider: &str, path: &str| {
            let settings = json!({"provider":provider, "model":"synthetic", "max_output_tokens":42,
                "endpoint":format!("http://127.0.0.1/v1/{path}")});
            let cfg = Config::parse(&settings.to_string(), |_| panic!()).unwrap();
            super::request(&cfg, &request)
        };
        let official = payload("loopback-responses", "responses");
        let chat = payload("openai-chat", "chat/completions");
        assert_eq!(official["input"], chat["messages"][1]["content"]);
        assert_eq!(official["store"], false);
        assert_eq!(official["max_output_tokens"], 42);
        assert_eq!(chat["max_tokens"], 42);
        for payload in [official, chat] {
            assert!(!payload.to_string().contains("private"));
        }
    }

    #[test]
    fn deepseek_options_require_exact_bound_endpoint_and_model() {
        let turn = ModelRequest {
            step: 1,
            max_steps: 2,
            phase: Phase::Started,
            target_root: "private-root",
            notes: &[],
            observation: None,
        };
        let flash = "deepseek-flash";
        let payload = |url: &str, model: &str| {
            let settings = json!({"provider":"openai-chat", "model":model, "endpoint":url,
                "key_env":"ARIES_AUDIT_COMPAT_KEY", "max_output_tokens":512});
            let cfg = Config::parse(&settings.to_string(), |name| match name {
                "ARIES_AUDIT_COMPAT_ENDPOINT" => Some(url.into()),
                "ARIES_AUDIT_COMPAT_KEY" => Some("synthetic-only".into()),
                _ => panic!(),
            })
            .unwrap();
            request(&cfg, &turn)
        };
        let body = payload("https://api.deepseek.com/chat/completions", flash);
        assert!(INSTRUCTIONS.contains("JSON"));
        assert_eq!(
            body,
            json!({
                "model":flash, "stream":true, "stream_options":{"include_usage":true},
                "max_tokens":512, "thinking":{"type":"disabled"}, "response_format":{"type":"json_object"},
                "messages":[{"role":"system","content":INSTRUCTIONS},
                    {"role":"user","content":json!({"phase":"started","observation":null}).to_string()}]
            })
        );
        for other in [
            payload("https://api.deepseek.com.invalid/chat/completions", flash),
            payload("https://api.deepseek.com/v1/chat/completions", flash),
            payload(DEEPSEEK, "synthetic"),
        ] {
            assert!(other.get("thinking").is_none() && other.get("response_format").is_none());
        }
    }

    #[test]
    fn no_aliases_extra_fields_duplicate_keys_or_prose() {
        for text in [
            r#"{"action":"request-quality-check","target_override":null}"#,
            r#"{"action":"request-quality-check","claim":null}"#,
            r#"{"action":"request-quality-check","action":"request-quality-check"}"#,
            r#"{"action":"conclude","claim":"clean","claim":"clean"}"#,
            r#"{"action":"conclude","claim":"observed"}"#,
            r#"{"action":"conclude","claim":"clean","summary":"lie"}"#,
            r#"{"action":"conclude","claim":{"clean":null}}"#,
            r#"{"action":"conclude","claim":"clean"}{}"#,
            r#"{"action":"tool-call"}"#,
            r#"["request-quality-check"]"#,
            "not JSON",
        ] {
            assert_eq!(decision(text), Err(Failure::InvalidDecision), "{text}");
        }
    }
}
