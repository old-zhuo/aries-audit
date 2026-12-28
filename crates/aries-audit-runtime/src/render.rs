//! Session renderers: a deterministic JSON document and a plain text summary.
//!
//! Both are pure functions of [`SessionOutcome`] and reuse the stage 1 report
//! renderers for the embedded audit report, so an agent run never invents a
//! second opinion about the tree: the `audit` object is the very document
//! `aries-audit review --format json` prints, only re-indented by two spaces.

use std::fmt::Write as _;

use aries_audit_core::VERSION;
use aries_audit_core::audit::TOOL_NAME;
use aries_audit_core::report::{json_string, render_json, render_text};

use crate::session::{
    COMMAND_LABEL, Event, SESSION_SCHEMA_VERSION, SIMULATION_NOTE, SessionOutcome,
};

fn push_items(out: &mut String, key: &str, items: &[String]) {
    if items.is_empty() {
        let _ = writeln!(out, "  \"{key}\": [],");
        return;
    }
    let _ = writeln!(out, "  \"{key}\": [");
    out.push_str(&items.join(",\n"));
    out.push_str("\n  ],\n");
}

fn optional_string(value: Option<&str>) -> String {
    match value {
        Some(text) => json_string(text),
        None => "null".to_string(),
    }
}

fn command(outcome: &SessionOutcome) -> &'static str {
    if outcome.model.simulated {
        COMMAND_LABEL
    } else {
        "agent model"
    }
}

fn tokens(value: Option<u64>, unknown: &str) -> String {
    value.map_or_else(|| unknown.to_owned(), |n| n.to_string())
}

/// Render the session as a deterministic, pretty printed JSON document.
pub fn render_session_json(outcome: &SessionOutcome) -> String {
    let mut out = String::new();
    out.push_str("{\n");
    let _ = writeln!(out, "  \"schema_version\": {SESSION_SCHEMA_VERSION},");
    out.push_str("  \"tool\": {\n");
    let _ = writeln!(out, "    \"name\": {},", json_string(TOOL_NAME));
    let _ = writeln!(out, "    \"version\": {}", json_string(VERSION));
    out.push_str("  },\n");
    let _ = writeln!(out, "  \"command\": {},", json_string(command(outcome)));

    out.push_str("  \"simulation\": {\n");
    let _ = writeln!(out, "    \"simulated\": {},", outcome.model.simulated);
    let _ = writeln!(out, "    \"model\": {},", json_string(outcome.model.id));
    let _ = writeln!(
        out,
        "    \"model_source\": {},",
        json_string(outcome.model.source)
    );
    let _ = writeln!(
        out,
        "    \"script_entries\": {},",
        outcome.model.script_entries
    );
    let _ = writeln!(
        out,
        "    \"note\": {}",
        json_string(if outcome.model.simulated {
            SIMULATION_NOTE
        } else {
            "HTTP adapter selected; this is not proof of live inference"
        })
    );
    out.push_str("  },\n");

    if let Some((requests, usage)) = outcome.usage {
        let _ = writeln!(out, "  \"requests\": {requests},");
        let _ = writeln!(
            out,
            "  \"usage\": {{ \"input_tokens\": {}, \"output_tokens\": {}, \"total_tokens\": {} }},",
            tokens(usage.input_tokens, "null"),
            tokens(usage.output_tokens, "null"),
            tokens(usage.total_tokens, "null")
        );
    }
    out.push_str("  \"target\": {\n");
    let _ = writeln!(out, "    \"root\": {},", json_string(&outcome.target_root));
    out.push_str("    \"relative_path_style\": \"forward-slash\"\n");
    out.push_str("  },\n");

    let _ = writeln!(out, "  \"steps\": {},", outcome.steps);
    let _ = writeln!(out, "  \"max_steps\": {},", outcome.max_steps);
    let _ = writeln!(
        out,
        "  \"end_reason\": {},",
        json_string(outcome.end_reason())
    );

    let _ = writeln!(out, "  \"complete\": {},", outcome.complete());
    let _ = writeln!(out, "  \"exit_code\": {},", outcome.exit_code());
    match &outcome.conclusion {
        Some(conclusion) => {
            out.push_str("  \"conclusion\": {\n");
            let _ = writeln!(
                out,
                "    \"claim\": {},",
                json_string(conclusion.claim.as_str())
            );
            let _ = writeln!(out, "    \"summary\": {}", json_string(&conclusion.summary));
            out.push_str("  },\n");
        }
        None => out.push_str("  \"conclusion\": null,\n"),
    }

    let events: Vec<String> = outcome.events.iter().map(event_item).collect();
    push_items(&mut out, "events", &events);

    match &outcome.audit {
        Some(report) => {
            out.push_str("  \"audit\": ");
            let rendered = render_json(report);
            let rendered = rendered.strip_suffix('\n').unwrap_or(&rendered);
            for (index, line) in rendered.lines().enumerate() {
                if index == 0 {
                    out.push_str(line);
                } else {
                    out.push_str("  ");
                    out.push_str(line);
                }
                out.push('\n');
            }
        }
        None => out.push_str("  \"audit\": null\n"),
    }

    out.push_str("}\n");
    out
}

fn event_item(event: &Event) -> String {
    let mut item = String::new();
    item.push_str("    {\n");
    let _ = writeln!(item, "      \"seq\": {},", event.seq);
    let _ = writeln!(item, "      \"step\": {},", event.step);
    let _ = writeln!(item, "      \"kind\": {},", json_string(event.kind));
    let _ = writeln!(item, "      \"from\": {},", optional_string(event.from));
    let _ = writeln!(item, "      \"to\": {},", optional_string(event.to));
    let _ = writeln!(item, "      \"detail\": {}", json_string(&event.detail));
    item.push_str("    }");
    item
}

/// Render the session for a terminal.
pub fn render_session_text(outcome: &SessionOutcome) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "aries-audit {VERSION} {} (session schema {SESSION_SCHEMA_VERSION})",
        command(outcome)
    );
    if outcome.model.simulated {
        let _ = writeln!(out, "SIMULATION: {SIMULATION_NOTE}");
    }
    let _ = writeln!(
        out,
        "model: {} (source={}, script entries={})",
        outcome.model.id, outcome.model.source, outcome.model.script_entries
    );
    if let Some((requests, usage)) = outcome.usage {
        let _ = writeln!(
            out,
            "requests={requests} tokens: input={} output={} total={}",
            tokens(usage.input_tokens, "unknown"),
            tokens(usage.output_tokens, "unknown"),
            tokens(usage.total_tokens, "unknown")
        );
    }
    let _ = writeln!(out, "target: {}", outcome.target_root);
    let _ = writeln!(
        out,
        "budget: max_steps={} steps_used={}",
        outcome.max_steps, outcome.steps
    );

    let _ = writeln!(out, "\nevents ({}):", outcome.events.len());
    for event in &outcome.events {
        let _ = writeln!(
            out,
            "  {:>2}  step={}  {:<22}  {} -> {}  {}",
            event.seq,
            event.step,
            event.kind,
            event.from.unwrap_or("-"),
            event.to.unwrap_or("-"),
            event.detail
        );
    }

    let _ = writeln!(
        out,
        "\nsummary: steps={} max_steps={} end_reason={} complete={} exit_code={}",
        outcome.steps,
        outcome.max_steps,
        outcome.end_reason(),
        outcome.complete(),
        outcome.exit_code()
    );
    match &outcome.conclusion {
        Some(conclusion) => {
            let _ = writeln!(
                out,
                "conclusion: claim={} summary={}",
                conclusion.claim.as_str(),
                conclusion.summary
            );
        }
        None => out.push_str("conclusion: none (the session did not conclude)\n"),
    }

    match &outcome.audit {
        Some(report) => {
            out.push_str("\n--- deterministic core audit report ---\n");
            out.push_str(&render_text(report));
        }
        None => out.push_str("\naudit: not executed\n"),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    use aries_audit_core::{ScanOptions, resolve_target, run_audit};

    use crate::decision::{Claim, ModelInfo};
    use crate::phase::Phase;
    use crate::session::Conclusion;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("fixtures")
            .join(name)
    }

    /// Representative session over the `issues` fixture. The audit report is
    /// real (produced by `aries_audit_core::run_audit`), only the event list
    /// is shortened.
    fn sample_outcome(phase: Phase, claim: Option<Claim>) -> SessionOutcome {
        let target = resolve_target(&fixture("issues")).expect("fixture issues resolves");
        let audit = if claim.is_some() {
            Some(run_audit(&target, &ScanOptions::default()))
        } else {
            None
        };
        SessionOutcome {
            phase,
            steps: 3,
            max_steps: 8,
            usage: None,
            model: ModelInfo {
                id: "scripted-mock",
                source: "built-in",
                simulated: true,
                script_entries: 3,
            },
            target_root: target.display_root.clone(),
            events: vec![
                Event {
                    seq: 1,
                    step: 0,
                    kind: "session-started",
                    from: None,
                    to: Some("started"),
                    detail: "model=scripted-mock max_steps=8".to_string(),
                },
                Event {
                    seq: 2,
                    step: 1,
                    kind: "decision",
                    from: Some("started"),
                    to: None,
                    detail: "note: look around".to_string(),
                },
                Event {
                    seq: 3,
                    step: 3,
                    kind: "session-finished",
                    from: Some(phase.as_str()),
                    to: None,
                    detail: format!("end_reason={} steps=3 max_steps=8", phase.as_str()),
                },
            ],
            conclusion: claim.map(|claim| Conclusion {
                claim,
                summary: "simulated summary".to_string(),
            }),
            audit,
        }
    }

    #[test]
    fn json_documents_the_whole_session() {
        let outcome = sample_outcome(Phase::Concluded, Some(Claim::IssuesFound));
        let json = render_session_json(&outcome);
        for needle in [
            "\"schema_version\": 1,",
            "\"command\": \"agent demo\",",
            "\"simulated\": true,",
            "\"model\": \"scripted-mock\",",
            "\"model_source\": \"built-in\",",
            "\"steps\": 3,",
            "\"max_steps\": 8,",
            "\"end_reason\": \"concluded\",",
            "\"claim\": \"issues-found\",",
            "\"seq\": 1,",
            "\"kind\": \"session-started\",",
            "\"audit\": {",
            "\"outcome\": \"issues-found\"",
        ] {
            assert!(json.contains(needle), "json is missing {needle}:\n{json}");
        }
        assert!(json.ends_with("}\n"));
    }

    #[test]
    fn json_key_order_is_stable() {
        let outcome = sample_outcome(Phase::Concluded, Some(Claim::IssuesFound));
        let json = render_session_json(&outcome);
        let order = [
            "\n  \"schema_version\"",
            "\n  \"tool\"",
            "\n  \"command\"",
            "\n  \"simulation\"",
            "\n  \"target\"",
            "\n  \"steps\"",
            "\n  \"max_steps\"",
            "\n  \"end_reason\"",
            "\n  \"complete\"",
            "\n  \"exit_code\"",
            "\n  \"conclusion\"",
            "\n  \"events\"",
            "\n  \"audit\"",
        ];
        let mut last = 0usize;
        for key in order {
            let position = json
                .find(key)
                .unwrap_or_else(|| panic!("key {key} is missing"));
            assert!(position >= last, "key {key} is out of order");
            last = position;
        }
    }

    #[test]
    fn a_session_without_an_audit_renders_nulls() {
        let outcome = sample_outcome(Phase::ActionRejected, None);
        let json = render_session_json(&outcome);
        assert!(json.contains("  \"conclusion\": null,"), "{json}");
        assert!(json.trim_end().ends_with("\"audit\": null\n}"), "{json}");
        assert!(!json.contains("\"audit\": {"));
    }

    #[test]
    fn the_embedded_audit_object_is_the_stage_one_document() {
        let outcome = sample_outcome(Phase::Concluded, Some(Claim::IssuesFound));
        let json = render_session_json(&outcome);
        let expected = render_json(outcome.audit.as_ref().expect("audit"));
        for line in expected.lines() {
            let indented = format!("  {line}");
            assert!(
                json.contains(&indented),
                "embedded audit is missing line {line:?}"
            );
        }
    }

    #[test]
    fn json_escapes_the_conclusion_summary() {
        let mut outcome = sample_outcome(Phase::Concluded, Some(Claim::IssuesFound));
        if let Some(conclusion) = outcome.conclusion.as_mut() {
            conclusion.summary = "quote \" backslash \\ tab \t".to_string();
        }
        let json = render_session_json(&outcome);
        assert!(
            json.contains(r#""summary": "quote \" backslash \\ tab \t""#),
            "{json}"
        );
    }

    #[test]
    fn text_output_marks_the_simulation_and_lists_events() {
        let outcome = sample_outcome(Phase::Concluded, Some(Claim::IssuesFound));
        let text = render_session_text(&outcome);
        assert!(text.contains("SIMULATION: decisions come from a local script"));
        assert!(text.contains("events ("));
        assert!(text.contains("session-started"));
        assert!(text.contains("summary: steps=3 max_steps=8 end_reason=concluded"));
        assert!(text.contains("conclusion: claim=issues-found"));
        assert!(text.contains("--- deterministic core audit report ---"));
    }

    #[test]
    fn text_output_says_when_the_audit_did_not_run() {
        let outcome = sample_outcome(Phase::Cancelled, None);
        let text = render_session_text(&outcome);
        assert!(text.contains("end_reason=cancelled"));
        assert!(text.contains("conclusion: none"));
        assert!(text.contains("audit: not executed"));
    }

    #[test]
    fn a_conclusion_is_rendered_only_when_it_exists() {
        let outcome = SessionOutcome {
            conclusion: Some(Conclusion {
                claim: Claim::Clean,
                summary: "simulated summary".to_string(),
            }),
            ..sample_outcome(Phase::Concluded, None)
        };
        let json = render_session_json(&outcome);
        assert!(json.contains("\"claim\": \"clean\""));
    }
}
