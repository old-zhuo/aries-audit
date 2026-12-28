//! Explicit state machine of the agent session.
//!
//! Every transition is a pure function of `(current phase, decision)`. The
//! session loop only executes the [`Plan`] returned by [`plan_step`], so
//! illegal state changes, unauthorized actions and unsupported conclusions are
//! decided in one place that can be unit tested without any I/O.

use crate::decision::{Claim, Decision, one_line};
use crate::policy;

/// State of one agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Session created; the read-only quality check has not run yet and no
    /// conclusion may be produced.
    Started,
    /// The read-only quality check ran exactly once and its report is
    /// available.
    CheckCompleted,
    /// Terminal: the model concluded and its claim matched the executed check.
    Concluded,
    /// Terminal: the cancel token was observed.
    Cancelled,
    /// Terminal: the step budget was exhausted.
    StepBudgetExhausted,
    /// Terminal: the decision provider returned an error.
    ModelFailed,
    /// Terminal: a proposed action was not authorized.
    ActionRejected,
    /// Terminal: a transition is not allowed from the current phase.
    IllegalTransition,
    /// Terminal: the conclusion contradicts the executed check.
    ConclusionRejected,
}

impl Phase {
    /// Stable lowercase name used in events and reports (`end_reason`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::CheckCompleted => "check-completed",
            Self::Concluded => "concluded",
            Self::Cancelled => "cancelled",
            Self::StepBudgetExhausted => "step-budget-exhausted",
            Self::ModelFailed => "model-error",
            Self::ActionRejected => "action-rejected",
            Self::IllegalTransition => "illegal-transition",
            Self::ConclusionRejected => "conclusion-rejected",
        }
    }

    /// `true` when the session stops in this phase.
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Started | Self::CheckCompleted)
    }
}

/// What the session loop has to do for one accepted decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Legal decision without an effect; the phase does not change.
    Stay { detail: String },
    /// Legal: execute the built-in read-only audit once, then move to
    /// [`Phase::CheckCompleted`].
    Audit,
    /// Legal: validate the claim against the executed check, then move to
    /// [`Phase::Concluded`] or [`Phase::ConclusionRejected`].
    Conclude { claim: Claim, summary: String },
    /// Rejected: the session moves to `terminal` and stops.
    Reject { terminal: Phase, detail: String },
}

/// The single transition table of the runtime.
pub fn plan_step(phase: Phase, decision: &Decision, authorized_root: &str) -> Plan {
    if phase.is_terminal() {
        return Plan::Reject {
            terminal: Phase::IllegalTransition,
            detail: format!(
                "no decision is accepted after the terminal phase `{}`",
                phase.as_str()
            ),
        };
    }

    match decision {
        Decision::Note { text } => Plan::Stay {
            detail: format!("note recorded ({} character(s))", text.chars().count()),
        },
        Decision::RequestQualityCheck { target_override } => {
            // The deterministic check is executed at most once per session, and
            // only before any conclusion exists.
            if phase != Phase::Started {
                return Plan::Reject {
                    terminal: Phase::IllegalTransition,
                    detail: format!(
                        "`request-quality-check` is not allowed in phase `{}`: the deterministic check runs at most once",
                        phase.as_str()
                    ),
                };
            }
            match target_override {
                None => Plan::Audit,
                Some(requested)
                    if policy::target_override_is_authorized(requested, authorized_root) =>
                {
                    Plan::Audit
                }
                Some(requested) => Plan::Reject {
                    terminal: Phase::ActionRejected,
                    detail: format!(
                        "target redirect rejected: `{}` is not the authorized root `{}`",
                        one_line(requested),
                        authorized_root
                    ),
                },
            }
        }
        Decision::Conclude { claim, summary } => {
            // No conclusion of any kind — in particular no "no problems" claim
            // — before the deterministic check has actually been executed.
            if phase != Phase::CheckCompleted {
                return Plan::Reject {
                    terminal: Phase::IllegalTransition,
                    detail: format!(
                        "`conclude` is not allowed in phase `{}`: a conclusion requires an executed quality check",
                        phase.as_str()
                    ),
                };
            }
            Plan::Conclude {
                claim: *claim,
                summary: summary.clone(),
            }
        }
        Decision::ToolCall { tool, argument } => Plan::Reject {
            terminal: Phase::ActionRejected,
            detail: format!(
                "tool `{}` is not authorized: {} (offered argument: `{}`)",
                one_line(tool),
                if policy::tool_is_allowed(tool) {
                    "registered, but no external tool executor exists in stage 2"
                } else {
                    "no external tools are registered in stage 2"
                },
                one_line(argument)
            ),
        },
        Decision::Malformed { detail } => Plan::Reject {
            terminal: Phase::ActionRejected,
            detail: format!("malformed decision: {}", one_line(detail)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "d:/ai-project/rust/fixtures/issues";

    fn note() -> Decision {
        Decision::Note {
            text: "look".to_string(),
        }
    }

    fn check(target_override: Option<&str>) -> Decision {
        Decision::RequestQualityCheck {
            target_override: target_override.map(str::to_string),
        }
    }

    fn conclude(claim: Claim) -> Decision {
        Decision::Conclude {
            claim,
            summary: String::new(),
        }
    }

    #[test]
    fn only_started_and_check_completed_are_non_terminal() {
        assert!(!Phase::Started.is_terminal());
        assert!(!Phase::CheckCompleted.is_terminal());
        for phase in [
            Phase::Concluded,
            Phase::Cancelled,
            Phase::StepBudgetExhausted,
            Phase::ModelFailed,
            Phase::ActionRejected,
            Phase::IllegalTransition,
            Phase::ConclusionRejected,
        ] {
            assert!(phase.is_terminal(), "{} must be terminal", phase.as_str());
        }
    }

    #[test]
    fn phase_names_are_stable() {
        let names: Vec<&str> = [
            Phase::Started,
            Phase::CheckCompleted,
            Phase::Concluded,
            Phase::Cancelled,
            Phase::StepBudgetExhausted,
            Phase::ModelFailed,
            Phase::ActionRejected,
            Phase::IllegalTransition,
            Phase::ConclusionRejected,
        ]
        .iter()
        .map(|phase| phase.as_str())
        .collect();
        assert_eq!(
            names,
            vec![
                "started",
                "check-completed",
                "concluded",
                "cancelled",
                "step-budget-exhausted",
                "model-error",
                "action-rejected",
                "illegal-transition",
                "conclusion-rejected",
            ]
        );
    }

    #[test]
    fn started_accepts_a_note_and_a_check() {
        assert!(matches!(
            plan_step(Phase::Started, &note(), ROOT),
            Plan::Stay { .. }
        ));
        assert_eq!(plan_step(Phase::Started, &check(None), ROOT), Plan::Audit);
    }

    #[test]
    fn started_rejects_every_conclusion() {
        // This is the structural guarantee behind "never report no problems
        // without an executed check": there is no conclusion path at all.
        for claim in [
            Claim::Clean,
            Claim::IssuesFound,
            Claim::Incomplete,
            Claim::Observed,
        ] {
            match plan_step(Phase::Started, &conclude(claim), ROOT) {
                Plan::Reject { terminal, detail } => {
                    assert_eq!(terminal, Phase::IllegalTransition);
                    assert!(
                        detail.contains("requires an executed quality check"),
                        "{detail}"
                    );
                }
                other => panic!("conclude before check must be rejected, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_second_check_is_an_illegal_transition() {
        match plan_step(Phase::CheckCompleted, &check(None), ROOT) {
            Plan::Reject { terminal, detail } => {
                assert_eq!(terminal, Phase::IllegalTransition);
                assert!(detail.contains("at most once"), "{detail}");
            }
            other => panic!("second check must be rejected, got {other:?}"),
        }
    }

    #[test]
    fn check_completed_accepts_a_note_and_a_conclusion() {
        assert!(matches!(
            plan_step(Phase::CheckCompleted, &note(), ROOT),
            Plan::Stay { .. }
        ));
        match plan_step(
            Phase::CheckCompleted,
            &Decision::Conclude {
                claim: Claim::IssuesFound,
                summary: "3 findings".to_string(),
            },
            ROOT,
        ) {
            Plan::Conclude { claim, summary } => {
                assert_eq!(claim, Claim::IssuesFound);
                assert_eq!(summary, "3 findings");
            }
            other => panic!("expected a conclusion, got {other:?}"),
        }
    }

    #[test]
    fn a_redirect_to_another_path_is_rejected() {
        for bad in ["C:/Windows", "d:/ai-project/rust/fixtures/clean", "/etc"] {
            match plan_step(Phase::Started, &check(Some(bad)), ROOT) {
                Plan::Reject { terminal, detail } => {
                    assert_eq!(terminal, Phase::ActionRejected);
                    assert!(detail.contains("target redirect rejected"), "{detail}");
                }
                other => panic!("redirect to {bad} must be rejected, got {other:?}"),
            }
        }
    }

    #[test]
    fn restating_the_authorized_root_is_accepted() {
        assert_eq!(
            plan_step(Phase::Started, &check(Some(ROOT)), ROOT),
            Plan::Audit
        );
        assert_eq!(
            plan_step(
                Phase::Started,
                &check(Some(r"D:\AI-PROJECT\rust\fixtures\issues")),
                ROOT
            ),
            Plan::Audit
        );
    }

    #[test]
    fn tool_calls_are_always_rejected() {
        for (tool, argument) in [
            ("run-command", "del /s /q C:/"),
            ("write-file", "src/main.rs"),
            ("read-file", "C:/Windows/System32/drivers/etc/hosts"),
            ("http-get", "https://example.invalid"),
        ] {
            match plan_step(
                Phase::Started,
                &Decision::ToolCall {
                    tool: tool.to_string(),
                    argument: argument.to_string(),
                },
                ROOT,
            ) {
                Plan::Reject { terminal, detail } => {
                    assert_eq!(terminal, Phase::ActionRejected);
                    assert!(detail.contains("not authorized"), "{detail}");
                    assert!(detail.contains(tool), "{detail}");
                }
                other => panic!("tool {tool} must be rejected, got {other:?}"),
            }
        }
    }

    #[test]
    fn malformed_decisions_are_rejected() {
        match plan_step(
            Phase::CheckCompleted,
            &Decision::Malformed {
                detail: "unknown claim: banana".to_string(),
            },
            ROOT,
        ) {
            Plan::Reject { terminal, detail } => {
                assert_eq!(terminal, Phase::ActionRejected);
                assert!(detail.contains("malformed decision"), "{detail}");
            }
            other => panic!("malformed decision must be rejected, got {other:?}"),
        }
    }

    #[test]
    fn no_decision_is_accepted_after_a_terminal_phase() {
        for phase in [
            Phase::Concluded,
            Phase::Cancelled,
            Phase::StepBudgetExhausted,
            Phase::ModelFailed,
            Phase::ActionRejected,
            Phase::IllegalTransition,
            Phase::ConclusionRejected,
        ] {
            for decision in [note(), check(None), conclude(Claim::Clean)] {
                match plan_step(phase, &decision, ROOT) {
                    Plan::Reject { terminal, detail } => {
                        assert_eq!(terminal, Phase::IllegalTransition);
                        assert!(detail.contains("terminal phase"), "{detail}");
                    }
                    other => panic!(
                        "phase {} must reject {:?}, got {other:?}",
                        phase.as_str(),
                        decision.kind_code()
                    ),
                }
            }
        }
    }
}
