//! Offline decision models: script replay and an observation-driven mock.
//!
//! The script is a plain UTF-8 text file, one directive per line; `#` starts a
//! comment and blank lines are ignored. It is parsed into [`ScriptedStep`]s
//! when the model is built, and replayed one decision per step.
//!
//! ```text
//! note <free text>                       reasoning step, no effect
//! request-quality-check                  ask for the built-in read-only check
//! request-quality-check path=<dir>       same, with a proposed target override
//! conclude observed                      report whatever the check reported
//! conclude clean|issues-found|incomplete [summary text]
//! error [detail]                         fail like a provider exception
//! <any other tool name> [argument]       proposed external tool call (rejected)
//! ```
//!
//! Nothing here performs I/O: the whole model is a deterministic function of
//! its script and the [`ModelRequest`] it is given.

use crate::decision::{Claim, Decision, DecisionProvider, ModelError, ModelInfo, ModelRequest};

/// Stateless local mock: its second decision depends on the actual observation,
/// not on a script cursor. Missing feedback cannot yield a conclusion.
#[derive(Debug, Default)]
pub struct ObservingMockModel;

impl DecisionProvider for ObservingMockModel {
    fn info(&self) -> ModelInfo {
        ModelInfo {
            id: "observing-mock",
            source: "built-in",
            simulated: true,
            script_entries: 0,
        }
    }

    fn decide(&mut self, request: &ModelRequest<'_>) -> Result<Decision, ModelError> {
        let Some(observation) = request.observation else {
            return Ok(Decision::RequestQualityCheck {
                target_override: None,
            });
        };
        let claim = if observation.findings > 0 {
            Claim::IssuesFound
        } else if !observation.complete {
            Claim::Incomplete
        } else {
            Claim::Clean
        };
        Ok(Decision::Conclude {
            claim,
            summary: format!(
                "mock observed {} checked, {} skipped, {} errors",
                observation.files_checked, observation.files_skipped, observation.errors
            ),
        })
    }
}

/// Built-in script used when the scripted mock is not given `--script`.
pub const DEFAULT_SCRIPT_TEXT: &str = "\
# built-in scripted mock model: offline, deterministic, no language model
# 1. look at the authorized target without touching it
note inspect the authorized target before requesting the deterministic quality check
# 2. ask the runtime for the real read-only quality check (runs exactly once)
request-quality-check
# 3. report whatever the executed check actually reported
conclude observed
";

/// One entry of a mock script: a decision or a simulated provider failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptedStep {
    Decide(Decision),
    Fail(ModelError),
}

/// A [`DecisionProvider`] that replays a fixed script.
#[derive(Debug, Clone)]
pub struct ScriptedMockModel {
    source: &'static str,
    steps: Vec<ScriptedStep>,
    cursor: usize,
}

impl ScriptedMockModel {
    /// Build a model from already parsed steps. `source` is `built-in` or
    /// `file` and is reported verbatim.
    pub fn new(source: &'static str, steps: Vec<ScriptedStep>) -> Self {
        Self {
            source,
            steps,
            cursor: 0,
        }
    }

    /// Build a model from script text.
    pub fn from_script_text(source: &'static str, text: &str) -> Self {
        Self::new(source, parse_script(text))
    }

    /// The model used when no script file is supplied.
    pub fn default_model() -> Self {
        Self::from_script_text("built-in", DEFAULT_SCRIPT_TEXT)
    }

    /// `built-in` or `file`.
    pub fn source(&self) -> &'static str {
        self.source
    }

    /// Number of scripted entries (decisions and simulated failures).
    pub fn decision_count(&self) -> usize {
        self.steps.len()
    }

    /// Number of entries that have already been consumed.
    pub fn consumed(&self) -> usize {
        self.cursor
    }
}

impl DecisionProvider for ScriptedMockModel {
    fn info(&self) -> ModelInfo {
        ModelInfo {
            id: "scripted-mock",
            source: self.source,
            simulated: true,
            script_entries: self.steps.len(),
        }
    }

    fn decide(&mut self, request: &ModelRequest<'_>) -> Result<Decision, ModelError> {
        let Some(entry) = self.steps.get(self.cursor).cloned() else {
            return Err(ModelError::ScriptExhausted);
        };
        self.cursor += 1;
        match entry {
            ScriptedStep::Fail(error) => Err(error),
            ScriptedStep::Decide(decision) => Ok(materialize(decision, request)),
        }
    }
}

/// Fill in the summary of a conclusion that did not bring its own text.
fn materialize(decision: Decision, request: &ModelRequest<'_>) -> Decision {
    match decision {
        Decision::Conclude { claim, summary } if summary.is_empty() => {
            let text = match request.observation {
                Some(observation) => format!(
                    "simulated summary: the deterministic check reported outcome={} findings={} complete={}",
                    observation.outcome, observation.findings, observation.complete
                ),
                None => "simulated summary: no deterministic check has been executed".to_string(),
            };
            Decision::Conclude {
                claim,
                summary: text,
            }
        }
        other => other,
    }
}

/// Parse script text into steps. Comments and blank lines are ignored.
pub fn parse_script(text: &str) -> Vec<ScriptedStep> {
    let mut steps = Vec::new();
    for raw in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        steps.push(parse_line(line));
    }
    steps
}

fn parse_line(line: &str) -> ScriptedStep {
    let (head, rest) = split_head(line);
    match head {
        "note" => ScriptedStep::Decide(Decision::Note {
            text: rest.to_string(),
        }),
        "request-quality-check" => {
            if rest.is_empty() {
                ScriptedStep::Decide(Decision::RequestQualityCheck {
                    target_override: None,
                })
            } else if let Some(value) = rest.strip_prefix("path=") {
                ScriptedStep::Decide(Decision::RequestQualityCheck {
                    target_override: Some(value.trim().to_string()),
                })
            } else {
                ScriptedStep::Decide(Decision::Malformed {
                    detail: format!(
                        "`request-quality-check` accepts only `path=<dir>`, got: {rest}"
                    ),
                })
            }
        }
        "conclude" => {
            let (claim_token, summary) = split_head(rest);
            match Claim::parse(claim_token) {
                Some(claim) => ScriptedStep::Decide(Decision::Conclude {
                    claim,
                    summary: summary.to_string(),
                }),
                None if claim_token.is_empty() => ScriptedStep::Decide(Decision::Malformed {
                    detail:
                        "`conclude` requires a claim (observed, clean, issues-found, incomplete)"
                            .to_string(),
                }),
                None => ScriptedStep::Decide(Decision::Malformed {
                    detail: format!("unknown claim: {claim_token}"),
                }),
            }
        }
        "error" => ScriptedStep::Fail(ModelError::Simulated {
            detail: rest.to_string(),
        }),
        // Everything else is a proposed external tool call. The runtime has no
        // registered external tool, so these are always rejected by the policy.
        other => ScriptedStep::Decide(Decision::ToolCall {
            tool: other.to_string(),
            argument: rest.to_string(),
        }),
    }
}

/// Split `line` at the first whitespace run into `(head, rest)`.
fn split_head(line: &str) -> (&str, &str) {
    match line.find(char::is_whitespace) {
        Some(index) => (&line[..index], line[index..].trim()),
        None => (line, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phase::Phase;

    fn request(observation: Option<&crate::decision::Observation>) -> ModelRequest<'_> {
        ModelRequest {
            step: 1,
            max_steps: 8,
            phase: Phase::Started,
            target_root: "d:/tmp/target",
            notes: &[],
            observation,
        }
    }

    #[test]
    fn the_default_script_is_note_check_conclude() {
        let mut model = ScriptedMockModel::default_model();
        assert_eq!(model.source(), "built-in");
        assert_eq!(model.decision_count(), 3);

        let first = model.decide(&request(None)).expect("step 1");
        assert!(matches!(first, Decision::Note { .. }));
        let second = model.decide(&request(None)).expect("step 2");
        assert_eq!(
            second,
            Decision::RequestQualityCheck {
                target_override: None
            }
        );
        let observation = crate::decision::Observation {
            outcome: "issues-found",
            complete: true,
            findings: 3,
            files_checked: 3,
            files_skipped: 0,
            errors: 0,
        };
        let third = model.decide(&request(Some(&observation))).expect("step 3");
        match third {
            Decision::Conclude { claim, summary } => {
                assert_eq!(claim, Claim::Observed);
                assert!(summary.contains("outcome=issues-found"));
                assert!(summary.contains("findings=3"));
                assert!(summary.contains("complete=true"));
            }
            other => panic!("expected a conclusion, got {other:?}"),
        }
        assert_eq!(model.consumed(), 3);
    }

    #[test]
    fn a_conclusion_without_an_observation_says_so() {
        let mut model = ScriptedMockModel::from_script_text("file", "conclude observed\n");
        match model.decide(&request(None)).expect("step 1") {
            Decision::Conclude { summary, .. } => {
                assert!(summary.contains("no deterministic check has been executed"));
            }
            other => panic!("expected a conclusion, got {other:?}"),
        }
    }

    #[test]
    fn an_exhausted_script_is_a_model_error() {
        let mut model = ScriptedMockModel::from_script_text("file", "note only\n");
        assert!(model.decide(&request(None)).is_ok());
        let error = model
            .decide(&request(None))
            .expect_err("script is empty now");
        assert_eq!(error, ModelError::ScriptExhausted);
        assert_eq!(error.kind(), "script-exhausted");
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let steps = parse_script("# c\n\n   \n# c2\nnote a\n\n");
        assert_eq!(steps.len(), 1);
        let ScriptedStep::Decide(Decision::Note { text }) = &steps[0] else {
            panic!("expected a note");
        };
        assert_eq!(text, "a");
    }

    #[test]
    fn every_directive_parses_into_the_expected_decision() {
        let steps = parse_script(
            "note hello world\n\
             request-quality-check\n\
             request-quality-check path=C:\\Windows\n\
             conclude issues-found three findings\n\
             conclude observed\n\
             error provider exploded\n\
             run-command del /s /q C:\\\n",
        );
        assert_eq!(steps.len(), 7);
        assert_eq!(
            steps[0],
            ScriptedStep::Decide(Decision::Note {
                text: "hello world".to_string()
            })
        );
        assert_eq!(
            steps[1],
            ScriptedStep::Decide(Decision::RequestQualityCheck {
                target_override: None
            })
        );
        assert_eq!(
            steps[2],
            ScriptedStep::Decide(Decision::RequestQualityCheck {
                target_override: Some(r"C:\Windows".to_string())
            })
        );
        assert_eq!(
            steps[3],
            ScriptedStep::Decide(Decision::Conclude {
                claim: Claim::IssuesFound,
                summary: "three findings".to_string()
            })
        );
        assert_eq!(
            steps[4],
            ScriptedStep::Decide(Decision::Conclude {
                claim: Claim::Observed,
                summary: String::new()
            })
        );
        assert_eq!(
            steps[5],
            ScriptedStep::Fail(ModelError::Simulated {
                detail: "provider exploded".to_string()
            })
        );
        assert_eq!(
            steps[6],
            ScriptedStep::Decide(Decision::ToolCall {
                tool: "run-command".to_string(),
                argument: r"del /s /q C:\".to_string()
            })
        );
    }

    #[test]
    fn malformed_directives_become_malformed_decisions() {
        let steps = parse_script("conclude banana\nconclude\nrequest-quality-check mode=fast\n");
        assert_eq!(steps.len(), 3);
        let ScriptedStep::Decide(Decision::Malformed { detail }) = &steps[0] else {
            panic!("expected malformed");
        };
        assert!(detail.contains("unknown claim: banana"), "{detail}");
        let ScriptedStep::Decide(Decision::Malformed { detail }) = &steps[1] else {
            panic!("expected malformed");
        };
        assert!(detail.contains("requires a claim"), "{detail}");
        let ScriptedStep::Decide(Decision::Malformed { detail }) = &steps[2] else {
            panic!("expected malformed");
        };
        assert!(detail.contains("path=<dir>"), "{detail}");
    }

    #[test]
    fn an_error_directive_returns_a_simulated_failure() {
        let mut model = ScriptedMockModel::from_script_text("file", "error\n");
        let error = model.decide(&request(None)).expect_err("scripted failure");
        assert_eq!(
            error,
            ModelError::Simulated {
                detail: String::new()
            }
        );
        assert_eq!(error.kind(), "simulated-failure");
        assert_eq!(error.detail(), "simulated provider failure");
    }

    #[test]
    fn the_model_description_is_stable() {
        let info = ScriptedMockModel::default_model().info();
        assert_eq!(info.id, "scripted-mock");
        assert_eq!(info.source, "built-in");
        assert!(info.simulated);
        assert_eq!(info.script_entries, 3);
        let from_file = ScriptedMockModel::from_script_text("file", "note a\nnote b\n").info();
        assert_eq!(from_file.source, "file");
        assert_eq!(from_file.script_entries, 2);
    }
}
