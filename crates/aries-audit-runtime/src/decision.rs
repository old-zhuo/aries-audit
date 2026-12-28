//! Data-only decision protocol between the agent runtime and a decision model.
//!
//! A provider never receives a filesystem handle, a process handle or a
//! socket. It sees a [`ModelRequest`] (plain data) and answers with a
//! [`Decision`], which is also plain data. The runtime — not the provider —
//! decides whether a decision is allowed and what it is allowed to touch.

use crate::phase::Phase;

/// What a decision model claims about the audited tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// "the deterministic check reported no problems".
    Clean,
    /// "the deterministic check reported problems".
    IssuesFound,
    /// "the deterministic check could not check everything and reported
    /// nothing".
    Incomplete,
    /// "report whatever the executed check actually reported" — the model makes
    /// no independent claim, so the runtime resolves it from the report.
    Observed,
}

impl Claim {
    /// Stable lowercase name used in events and reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::IssuesFound => "issues-found",
            Self::Incomplete => "incomplete",
            Self::Observed => "observed",
        }
    }

    /// Parse a claim name from a mock script (`auto` is an alias for
    /// `observed`).
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "clean" => Some(Self::Clean),
            "issues-found" => Some(Self::IssuesFound),
            "incomplete" => Some(Self::Incomplete),
            "observed" | "auto" => Some(Self::Observed),
            _ => None,
        }
    }
}

/// One decision produced by a model provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Free-form reasoning step. The runtime records it and changes nothing
    /// else.
    Note { text: String },
    /// Ask the runtime to execute the built-in read-only quality check.
    /// `target_override` is an optional path the model *proposes*; it is only
    /// ever compared as text with the authorized root and never opened.
    RequestQualityCheck { target_override: Option<String> },
    /// Final answer of the session.
    Conclude { claim: Claim, summary: String },
    /// Any other proposed action: a tool name plus a free-form argument. The
    /// runtime has no external tool registered, so these are always rejected.
    ToolCall { tool: String, argument: String },
    /// The provider produced something the runtime cannot interpret.
    Malformed { detail: String },
}

impl Decision {
    /// Stable machine code used in events and reports.
    pub fn kind_code(&self) -> &'static str {
        match self {
            Self::Note { .. } => "note",
            Self::RequestQualityCheck { .. } => "request-quality-check",
            Self::Conclude { .. } => "conclude",
            Self::ToolCall { .. } => "tool-call",
            Self::Malformed { .. } => "malformed",
        }
    }

    /// Deterministic one line description used in the event log.
    pub fn render(&self) -> String {
        match self {
            Self::Note { text } => format!("note: {}", one_line(text)),
            Self::RequestQualityCheck {
                target_override: None,
            } => "request-quality-check".to_string(),
            Self::RequestQualityCheck {
                target_override: Some(path),
            } => format!("request-quality-check path={}", one_line(path)),
            Self::Conclude { claim, summary } => {
                if summary.is_empty() {
                    format!("conclude {}", claim.as_str())
                } else {
                    format!("conclude {}: {}", claim.as_str(), one_line(summary))
                }
            }
            Self::ToolCall { tool, argument } => {
                if argument.is_empty() {
                    format!("tool-call {}", one_line(tool))
                } else {
                    format!("tool-call {} {}", one_line(tool), one_line(argument))
                }
            }
            Self::Malformed { detail } => format!("malformed: {}", one_line(detail)),
        }
    }
}

/// Collapse control characters so a detail string always renders on one line.
pub fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' | '\r' | '\t' => out.push(' '),
            control if control.is_control() => out.push('?'),
            other => out.push(other),
        }
    }
    out
}

/// Summary of an already executed deterministic check, as offered to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// `clean`, `issues-found` or `incomplete`.
    pub outcome: &'static str,
    pub complete: bool,
    pub findings: usize,
    pub files_checked: usize,
    pub files_skipped: usize,
    pub errors: usize,
}

/// Everything a provider may see when it is asked for the next decision.
#[derive(Debug, Clone)]
pub struct ModelRequest<'a> {
    /// 1-based number of the step that is about to be decided.
    pub step: u32,
    pub max_steps: u32,
    /// Current state of the session.
    pub phase: Phase,
    /// Authorized target root, forward slashes (read-only information).
    pub target_root: &'a str,
    /// Notes recorded by earlier `note` decisions.
    pub notes: &'a [String],
    /// Set once the deterministic check has been executed.
    pub observation: Option<&'a Observation>,
}

/// A provider failure. Ends the session in [`Phase::ModelFailed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// The scripted provider ran out of scripted decisions.
    ScriptExhausted,
    /// The provider failed on purpose (simulated exception).
    Simulated { detail: String },
    /// Only a fixed local classification, never a transport error or response.
    Provider { code: &'static str },
}

impl ModelError {
    /// Stable machine code used in events.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::ScriptExhausted => "script-exhausted",
            Self::Simulated { .. } => "simulated-failure",
            Self::Provider { code } => code,
        }
    }

    /// Human readable description.
    pub fn detail(&self) -> String {
        match self {
            Self::ScriptExhausted => {
                "the mock script has no decision left for this step".to_string()
            }
            Self::Provider { .. } => "model request failed".to_string(),
            Self::Simulated { detail } => {
                if detail.is_empty() {
                    "simulated provider failure".to_string()
                } else {
                    detail.clone()
                }
            }
        }
    }
}

/// Identification of a decision provider, recorded in the session report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    /// Stable identifier, for example `scripted-mock`.
    pub id: &'static str,
    /// Where the decisions come from: `built-in`, `file` or `custom`.
    pub source: &'static str,
    /// `true` when the decisions do not come from a real language model.
    pub simulated: bool,
    /// Number of scripted entries, `0` when not applicable.
    pub script_entries: usize,
}

/// Provider-reported token counts. Missing values are not zeros.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

/// A replaceable source of decisions. The session knows no transport details.
pub trait DecisionProvider {
    /// How this provider should be described in the session report.
    fn info(&self) -> ModelInfo;
    /// Attempted requests and aggregate usage, if applicable.
    fn usage(&self) -> Option<(u32, TokenUsage)> {
        None
    }
    /// Produce the next decision for `request`.
    fn decide(&mut self, request: &ModelRequest<'_>) -> Result<Decision, ModelError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_names_round_trip() {
        for claim in [
            Claim::Clean,
            Claim::IssuesFound,
            Claim::Incomplete,
            Claim::Observed,
        ] {
            assert_eq!(Claim::parse(claim.as_str()), Some(claim));
        }
        assert_eq!(Claim::parse("auto"), Some(Claim::Observed));
        assert_eq!(Claim::parse("looks-fine"), None);
    }

    #[test]
    fn decision_codes_and_rendering_are_stable() {
        let note = Decision::Note {
            text: "look around".to_string(),
        };
        assert_eq!(note.kind_code(), "note");
        assert_eq!(note.render(), "note: look around");

        let check = Decision::RequestQualityCheck {
            target_override: None,
        };
        assert_eq!(check.kind_code(), "request-quality-check");
        assert_eq!(check.render(), "request-quality-check");

        let redirected = Decision::RequestQualityCheck {
            target_override: Some("C:/Windows".to_string()),
        };
        assert_eq!(redirected.render(), "request-quality-check path=C:/Windows");

        let conclude = Decision::Conclude {
            claim: Claim::IssuesFound,
            summary: "  3 findings ".to_string(),
        };
        assert_eq!(conclude.kind_code(), "conclude");
        // One separator space plus the original two leading spaces, no trimming.
        assert_eq!(
            conclude.render(),
            concat!("conclude issues-found: ", "  3 findings ")
        );
        let plain = Decision::Conclude {
            claim: Claim::Observed,
            summary: "done".to_string(),
        };
        assert_eq!(plain.render(), "conclude observed: done");

        let bare = Decision::Conclude {
            claim: Claim::Clean,
            summary: String::new(),
        };
        assert_eq!(bare.render(), "conclude clean");

        let tool = Decision::ToolCall {
            tool: "run-command".to_string(),
            argument: "del /s /q".to_string(),
        };
        assert_eq!(tool.kind_code(), "tool-call");
        assert_eq!(tool.render(), "tool-call run-command del /s /q");

        let malformed = Decision::Malformed {
            detail: "unknown claim: banana".to_string(),
        };
        assert_eq!(malformed.kind_code(), "malformed");
        assert_eq!(malformed.render(), "malformed: unknown claim: banana");
    }

    #[test]
    fn one_line_collapses_control_characters() {
        assert_eq!(one_line("a\nb\rc\td\u{1}e"), "a b c d?e");
        assert_eq!(one_line("缺陷 文件"), "缺陷 文件");
    }

    #[test]
    fn model_error_descriptions_and_kinds_are_stable() {
        assert_eq!(ModelError::ScriptExhausted.kind(), "script-exhausted");
        assert!(!ModelError::ScriptExhausted.detail().is_empty());
        let simulated = ModelError::Simulated {
            detail: String::new(),
        };
        assert_eq!(simulated.kind(), "simulated-failure");
        assert_eq!(simulated.detail(), "simulated provider failure");
        let custom = ModelError::Simulated {
            detail: "boom".to_string(),
        };
        assert_eq!(custom.detail(), "boom");
    }
}
