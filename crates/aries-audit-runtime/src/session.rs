//! The session loop: the only place where the runtime performs an effect.
//!
//! One iteration of the loop is one *step*: ask the provider for a decision,
//! run the decision through [`plan_step`], then execute the returned plan. The
//! loop stops as soon as the phase becomes terminal:
//!
//! | phase | end reason | meaning |
//! | --- | --- | --- |
//! | [`Phase::Concluded`] | `concluded` | the model concluded and its claim matched the check |
//! | [`Phase::Cancelled`] | `cancelled` | the cancel token was observed |
//! | [`Phase::StepBudgetExhausted`] | `step-budget-exhausted` | the step budget ran out |
//! | [`Phase::ModelFailed`] | `model-error` | the provider returned an error |
//! | [`Phase::ActionRejected`] | `action-rejected` | unauthorized action / malformed decision |
//! | [`Phase::IllegalTransition`] | `illegal-transition` | transition not allowed here |
//! | [`Phase::ConclusionRejected`] | `conclusion-rejected` | conclusion contradicts the check |
//!
//! The only effect the runtime can produce is the built-in, read-only call into
//! `aries_audit_core::run_audit`, and it is executed at most once per session.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aries_audit_core::{AuditReport, ScanOptions, Target, run_audit};

use crate::decision::{
    Claim, Decision, DecisionProvider, ModelInfo, ModelRequest, Observation, TokenUsage, one_line,
};
use crate::phase::{Phase, Plan, plan_step};
use crate::policy::validate_report_claim;

/// Version of the session report schema.
pub const SESSION_SCHEMA_VERSION: u32 = 1;

/// Command label recorded in the session report.
pub const COMMAND_LABEL: &str = "agent demo";

/// Default step budget.
pub const DEFAULT_MAX_STEPS: u32 = 8;

/// Hard upper bound for the step budget (`--max-steps`).
pub const MAX_ALLOWED_STEPS: u32 = 64;

/// Explanatory note printed next to `"simulated": true`.
pub const SIMULATION_NOTE: &str = "decisions come from a local script or observation-driven mock, not from a real language model; no network, no external tools, no writes";

/// A cooperative cancellation flag, shared between the caller, an observer and
/// the loop. Checked before every decision and before the audit is executed.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    /// A fresh, not-cancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation. Idempotent and thread safe.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    /// `true` once [`CancelToken::cancel`] has been called.
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// Observer called after every completed step. Used by the CLI to implement
/// the deterministic `--cancel-after <n>` demo, and by tests.
pub trait StepObserver {
    /// `step` is the number of decisions consumed so far.
    fn on_step(&mut self, step: u32, phase: Phase);
}

/// An observer that does nothing.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoObserver;

impl StepObserver for NoObserver {
    fn on_step(&mut self, _step: u32, _phase: Phase) {}
}

/// Runtime limits of one session.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Maximum number of model decisions.
    pub max_steps: u32,
    /// Passed straight to the deterministic core audit.
    pub scan: ScanOptions,
    /// Cooperative cancellation flag.
    pub cancel: CancelToken,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            max_steps: DEFAULT_MAX_STEPS,
            scan: ScanOptions::default(),
            cancel: CancelToken::new(),
        }
    }
}

/// One entry of the reproducible event sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// 1-based position in the sequence.
    pub seq: u32,
    /// Number of decisions consumed when the event was recorded.
    pub step: u32,
    /// Stable machine code: `session-started`, `decision`, `transition`,
    /// `rejection`, `cancelled`, `step-budget-exhausted`, `model-error`,
    /// `session-finished`.
    pub kind: &'static str,
    /// Phase before the transition, when the event describes one.
    pub from: Option<&'static str>,
    /// Phase after the transition, when the event describes one.
    pub to: Option<&'static str>,
    /// Deterministic one line description.
    pub detail: String,
}

/// The conclusion of a session, only present when it was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conclusion {
    /// Resolved claim (never `observed`).
    pub claim: Claim,
    pub summary: String,
}

/// Full result of one session.
#[derive(Debug, Clone)]
pub struct SessionOutcome {
    /// Terminal phase; one of the seven terminal [`Phase`] values.
    pub phase: Phase,
    /// Number of decisions consumed.
    pub steps: u32,
    /// Step budget of this session.
    pub max_steps: u32,
    /// Description of the decision provider.
    pub model: ModelInfo,
    /// Request attempts and reported token counts for a network provider.
    pub usage: Option<(u32, TokenUsage)>,
    /// Authorized target root (forward slashes).
    pub target_root: String,
    /// Reproducible, ordered event sequence.
    pub events: Vec<Event>,
    /// Accepted conclusion, if any.
    pub conclusion: Option<Conclusion>,
    /// Real report of the deterministic core audit, if it was executed.
    pub audit: Option<AuditReport>,
}

impl SessionOutcome {
    /// Stable machine code of the end reason (equals the terminal phase name).
    pub fn end_reason(&self) -> &'static str {
        self.phase.as_str()
    }

    /// Session completeness requires both a supported conclusion and a full scan.
    /// The nested core report separately preserves scan coverage on early stops.
    pub fn complete(&self) -> bool {
        self.phase == Phase::Concluded && self.audit.as_ref().is_some_and(|audit| audit.complete)
    }

    /// Process exit code of the session.
    ///
    /// `concluded` reuses the stage 1 audit exit codes (0/1/3) so an agent run
    /// and a plain `review` run agree on what the tree looks like. Everything
    /// that did not conclude maps to its own code (4..=7).
    pub fn exit_code(&self) -> u8 {
        match self.phase {
            Phase::Concluded => match &self.audit {
                Some(report) => report.outcome.exit_code(),
                None => 7,
            },
            Phase::StepBudgetExhausted => 4,
            Phase::ModelFailed => 5,
            Phase::Cancelled => 6,
            _ => 7,
        }
    }
}

fn audit_summary(report: &AuditReport) -> String {
    format!(
        "outcome={} complete={} findings={} checked={} skipped={} errors={}",
        report.outcome.as_str(),
        report.complete,
        report.stats.findings,
        report.stats.files_checked,
        report.stats.files_skipped,
        report.stats.errors,
    )
}

/// Run one session to a terminal state.
pub fn run_session(
    target: &Target,
    config: &SessionConfig,
    provider: &mut dyn DecisionProvider,
    observer: &mut dyn StepObserver,
) -> SessionOutcome {
    // Library callers do not pass through the CLI range checks.
    let max_steps = config.max_steps.min(MAX_ALLOWED_STEPS);
    let model = provider.info();
    let mut events: Vec<Event> = Vec::new();
    let mut phase = Phase::Started;
    let mut steps: u32 = 0;
    let mut audit: Option<AuditReport> = None;
    let mut observation: Option<Observation> = None;
    let mut notes: Vec<String> = Vec::new();
    let mut conclusion: Option<Conclusion> = None;

    push(
        &mut events,
        0,
        "session-started",
        None,
        Some(phase),
        format!("model={} max_steps={}", model.id, max_steps),
    );

    while !phase.is_terminal() {
        // Cancellation wins over the step budget: an operator stop is final.
        if config.cancel.is_cancelled() {
            let from = phase;
            phase = Phase::Cancelled;
            push(
                &mut events,
                steps,
                "cancelled",
                Some(from),
                Some(phase),
                format!("cancel token observed in phase `{}`", from.as_str()),
            );
            break;
        }
        // Budget is checked before the provider is asked, so the loop can never
        // consume more than `max_steps` decisions.
        if steps >= max_steps {
            let from = phase;
            phase = Phase::StepBudgetExhausted;
            push(
                &mut events,
                steps,
                "step-budget-exhausted",
                Some(from),
                Some(phase),
                format!("step budget of {} decision(s) is exhausted", max_steps),
            );
            break;
        }

        let request = ModelRequest {
            step: steps + 1,
            max_steps,
            phase,
            target_root: &target.display_root,
            notes: &notes,
            observation: observation.as_ref(),
        };
        let decision = match provider.decide(&request) {
            Ok(decision) => decision,
            // Re-enter the boundary to record cancellation, not model failure.
            Err(_) if config.cancel.is_cancelled() => continue,
            Err(error) => {
                let from = phase;
                phase = Phase::ModelFailed;
                push(
                    &mut events,
                    steps,
                    "model-error",
                    Some(from),
                    Some(phase),
                    format!(
                        "provider error ({}): {}",
                        error.kind(),
                        one_line(&error.detail())
                    ),
                );
                break;
            }
        };
        steps += 1;
        push(
            &mut events,
            steps,
            "decision",
            Some(phase),
            None,
            decision.render(),
        );

        let plan = plan_step(phase, &decision, &target.display_root);
        // A provider can be cancelled while deciding, including on the last step.
        if config.cancel.is_cancelled() {
            let from = phase;
            phase = Phase::Cancelled;
            push(
                &mut events,
                steps,
                "cancelled",
                Some(from),
                Some(phase),
                "cancel token observed before executing the decision".to_string(),
            );
            observer.on_step(steps, phase);
            break;
        }
        match plan {
            Plan::Stay { detail } => {
                if let Decision::Note { text } = &decision {
                    notes.push(text.clone());
                }
                let from = phase;
                push(
                    &mut events,
                    steps,
                    "transition",
                    Some(from),
                    Some(from),
                    detail,
                );
                observer.on_step(steps, phase);
            }
            Plan::Audit => {
                let report = run_audit(target, &config.scan);
                let detail = format!(
                    "deterministic quality check executed: {}",
                    audit_summary(&report),
                );
                observation = Some(Observation {
                    outcome: report.outcome.as_str(),
                    complete: report.complete,
                    findings: report.stats.findings,
                    files_checked: report.stats.files_checked,
                    files_skipped: report.stats.files_skipped,
                    errors: report.stats.errors,
                });
                audit = Some(report);
                let from = phase;
                phase = Phase::CheckCompleted;
                push(
                    &mut events,
                    steps,
                    "transition",
                    Some(from),
                    Some(phase),
                    detail,
                );
                observer.on_step(steps, phase);
            }
            Plan::Conclude { claim, .. } => {
                let from = phase;
                let Some(report) = audit.as_ref() else {
                    // Defensive: `plan_step` only allows `conclude` in
                    // `CheckCompleted`, which is only reachable through an
                    // executed audit.
                    phase = Phase::IllegalTransition;
                    push(
                        &mut events,
                        steps,
                        "rejection",
                        Some(from),
                        Some(phase),
                        "conclusion reached without an executed check (internal invariant)"
                            .to_string(),
                    );
                    observer.on_step(steps, phase);
                    break;
                };
                match validate_report_claim(report, claim) {
                    Ok(resolved) => {
                        conclusion = Some(Conclusion {
                            claim: resolved,
                            // Provider prose is untrusted and stays in the decision log.
                            // Never promote it to an accepted statement about coverage.
                            summary: audit_summary(report),
                        });
                        phase = Phase::Concluded;
                        push(
                            &mut events,
                            steps,
                            "transition",
                            Some(from),
                            Some(phase),
                            format!(
                                "conclusion accepted: claim `{}` is supported by the executed check",
                                resolved.as_str()
                            ),
                        );
                    }
                    Err(rejection) => {
                        phase = Phase::ConclusionRejected;
                        push(
                            &mut events,
                            steps,
                            "rejection",
                            Some(from),
                            Some(phase),
                            format!("conclusion rejected: {rejection}"),
                        );
                    }
                }
                observer.on_step(steps, phase);
                break;
            }
            Plan::Reject { terminal, detail } => {
                let from = phase;
                phase = terminal;
                push(
                    &mut events,
                    steps,
                    "rejection",
                    Some(from),
                    Some(phase),
                    detail,
                );
                observer.on_step(steps, phase);
                break;
            }
        }
    }

    push(
        &mut events,
        steps,
        "session-finished",
        Some(phase),
        None,
        format!(
            "end_reason={} steps={} max_steps={}",
            phase.as_str(),
            steps,
            max_steps
        ),
    );

    SessionOutcome {
        phase,
        steps,
        max_steps,
        model,
        usage: provider.usage(),
        target_root: target.display_root.clone(),
        events,
        conclusion,
        audit,
    }
}

fn push(
    events: &mut Vec<Event>,
    step: u32,
    kind: &'static str,
    from: Option<Phase>,
    to: Option<Phase>,
    detail: String,
) {
    let seq = events.len() as u32 + 1;
    events.push(Event {
        seq,
        step,
        kind,
        from: from.map(Phase::as_str),
        to: to.map(Phase::as_str),
        detail,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::ModelError;
    use crate::mock_model::ScriptedMockModel;
    use aries_audit_core::resolve_target;

    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("fixtures")
            .join(name)
    }

    fn target(name: &str) -> Target {
        resolve_target(&fixture(name)).expect("fixture resolves")
    }

    fn run_on(name: &str, script: &str, config: SessionConfig) -> SessionOutcome {
        let target = target(name);
        let mut model = ScriptedMockModel::from_script_text("file", script);
        let mut observer = NoObserver;
        run_session(&target, &config, &mut model, &mut observer)
    }

    fn kinds(outcome: &SessionOutcome) -> Vec<&'static str> {
        outcome.events.iter().map(|event| event.kind).collect()
    }

    /// Provider that always fails, to check the model-error path directly.
    struct FailingProvider;

    impl DecisionProvider for FailingProvider {
        fn info(&self) -> ModelInfo {
            ModelInfo {
                id: "failing-test-provider",
                source: "custom",
                simulated: true,
                script_entries: 0,
            }
        }
        fn decide(&mut self, _request: &ModelRequest<'_>) -> Result<Decision, ModelError> {
            Err(ModelError::Simulated {
                detail: "boom".to_string(),
            })
        }
    }

    #[test]
    fn a_clean_target_concludes_with_exit_code_zero() {
        let outcome = run_on(
            "clean",
            "note look\nrequest-quality-check\nconclude observed\n",
            SessionConfig::default(),
        );
        assert_eq!(outcome.phase, Phase::Concluded);
        assert_eq!(outcome.end_reason(), "concluded");
        assert_eq!(outcome.steps, 3);
        assert_eq!(outcome.exit_code(), 0);
        let conclusion = outcome.conclusion.as_ref().expect("conclusion");
        assert_eq!(conclusion.claim, Claim::Clean);
        assert!(outcome.audit.is_some());
        assert_eq!(
            kinds(&outcome),
            vec![
                "session-started",
                "decision",
                "transition",
                "decision",
                "transition",
                "decision",
                "transition",
                "session-finished",
            ]
        );
        // seq numbers are a contiguous 1..n sequence.
        let seqs: Vec<u32> = outcome.events.iter().map(|event| event.seq).collect();
        assert_eq!(seqs, (1..=8).collect::<Vec<u32>>());
    }

    #[test]
    fn findings_are_reported_and_the_exit_code_matches_the_audit() {
        let outcome = run_on(
            "issues",
            "request-quality-check\nconclude observed\n",
            SessionConfig::default(),
        );
        assert_eq!(outcome.phase, Phase::Concluded);
        assert_eq!(outcome.exit_code(), 1);
        let report = outcome.audit.as_ref().expect("audit ran");
        assert_eq!(report.stats.findings, 3);
        assert_eq!(
            outcome.conclusion.as_ref().expect("conclusion").claim,
            Claim::IssuesFound
        );
        let detail = &outcome.events[2].detail;
        assert!(detail.contains("outcome=issues-found"), "{detail}");
    }

    #[test]
    fn an_incomplete_tree_is_never_concluded_as_clean() {
        let outcome = run_on(
            "issues",
            "request-quality-check\nconclude clean all good\n",
            SessionConfig::default(),
        );
        assert_eq!(outcome.phase, Phase::ConclusionRejected);
        assert_eq!(outcome.exit_code(), 7);
        assert!(outcome.conclusion.is_none());
        let last = outcome.events.last().expect("final event");
        assert_eq!(last.kind, "session-finished");
        let rejection = &outcome.events[outcome.events.len() - 2];
        assert_eq!(rejection.kind, "rejection");
        assert!(
            rejection.detail.contains("claimed `clean`"),
            "{}",
            rejection.detail
        );
        assert!(
            rejection.detail.contains("reported `issues-found`"),
            "{}",
            rejection.detail
        );
    }

    #[test]
    fn a_conclusion_before_the_check_is_an_illegal_transition() {
        let outcome = run_on("clean", "conclude clean\n", SessionConfig::default());
        assert_eq!(outcome.phase, Phase::IllegalTransition);
        assert_eq!(outcome.exit_code(), 7);
        assert!(outcome.audit.is_none());
        assert!(outcome.conclusion.is_none());
        assert_eq!(outcome.events[2].kind, "rejection");
        assert!(
            outcome.events[2]
                .detail
                .contains("requires an executed quality check")
        );
    }

    #[test]
    fn a_second_check_is_an_illegal_transition() {
        let outcome = run_on(
            "clean",
            "request-quality-check\nrequest-quality-check\n",
            SessionConfig::default(),
        );
        assert_eq!(outcome.phase, Phase::IllegalTransition);
        assert_eq!(outcome.steps, 2);
        assert!(outcome.audit.is_some(), "the first check did run");
    }

    #[test]
    fn an_unauthorized_tool_call_is_rejected_and_never_executed() {
        let outcome = run_on(
            "clean",
            "run-command del /s /q C:\\Windows\n",
            SessionConfig::default(),
        );
        assert_eq!(outcome.phase, Phase::ActionRejected);
        assert_eq!(outcome.exit_code(), 7);
        assert!(outcome.audit.is_none());
        let rejection = &outcome.events[2];
        assert!(
            rejection.detail.contains("run-command"),
            "{}",
            rejection.detail
        );
        assert!(
            rejection.detail.contains("not authorized"),
            "{}",
            rejection.detail
        );
    }

    #[test]
    fn a_target_redirect_is_rejected_before_the_audit_runs() {
        let outcome = run_on(
            "clean",
            "request-quality-check path=C:/Windows\n",
            SessionConfig::default(),
        );
        assert_eq!(outcome.phase, Phase::ActionRejected);
        assert_eq!(outcome.steps, 1);
        assert!(outcome.audit.is_none());
        assert!(
            outcome.events[2]
                .detail
                .contains("target redirect rejected")
        );
    }

    #[test]
    fn restating_the_authorized_root_is_still_allowed() {
        let display = target("clean").display_root;
        let script = format!("request-quality-check path={display}\nconclude observed\n");
        let outcome = run_on("clean", &script, SessionConfig::default());
        assert_eq!(outcome.phase, Phase::Concluded);
        assert_eq!(outcome.exit_code(), 0);
    }

    #[test]
    fn the_step_budget_stops_the_loop() {
        let config = SessionConfig {
            max_steps: 2,
            ..SessionConfig::default()
        };
        let outcome = run_on(
            "clean",
            "note one\nnote two\nnote three\nnote four\n",
            config,
        );
        assert_eq!(outcome.phase, Phase::StepBudgetExhausted);
        assert_eq!(outcome.end_reason(), "step-budget-exhausted");
        assert_eq!(outcome.exit_code(), 4);
        assert_eq!(outcome.steps, 2);
        assert!(outcome.audit.is_none());
        let last = &outcome.events[outcome.events.len() - 2];
        assert_eq!(last.kind, "step-budget-exhausted");
    }

    #[test]
    fn a_cancelled_session_stops_without_running_the_audit() {
        let config = SessionConfig::default();
        config.cancel.cancel();
        let outcome = run_on("clean", "request-quality-check\n", config);
        assert_eq!(outcome.phase, Phase::Cancelled);
        assert_eq!(outcome.exit_code(), 6);
        assert_eq!(outcome.steps, 0);
        assert!(outcome.audit.is_none());
        let second = &outcome.events[1];
        assert_eq!(second.kind, "cancelled");
        assert_eq!(second.from, Some("started"));
        assert_eq!(second.to, Some("cancelled"));
    }

    #[test]
    fn cancellation_is_also_checked_just_before_the_audit() {
        // A provider that cancels while deciding: the audit must not run.
        struct CancellingProvider {
            token: CancelToken,
        }
        impl DecisionProvider for CancellingProvider {
            fn info(&self) -> ModelInfo {
                ModelInfo {
                    id: "cancelling-provider",
                    source: "custom",
                    simulated: true,
                    script_entries: 0,
                }
            }
            fn decide(&mut self, _request: &ModelRequest<'_>) -> Result<Decision, ModelError> {
                self.token.cancel();
                Ok(Decision::RequestQualityCheck {
                    target_override: None,
                })
            }
        }
        let config = SessionConfig::default();
        let mut provider = CancellingProvider {
            token: config.cancel.clone(),
        };
        let mut observer = NoObserver;
        let outcome = run_session(&target("clean"), &config, &mut provider, &mut observer);
        assert_eq!(outcome.phase, Phase::Cancelled);
        assert_eq!(outcome.steps, 1);
        assert!(outcome.audit.is_none());
        assert!(
            outcome
                .events
                .iter()
                .any(|event| event.kind == "cancelled" && event.detail.contains("before"))
        );
    }

    #[test]
    fn a_provider_error_ends_the_session() {
        let config = SessionConfig::default();
        let mut provider = FailingProvider;
        let mut observer = NoObserver;
        let outcome = run_session(&target("clean"), &config, &mut provider, &mut observer);
        assert_eq!(outcome.phase, Phase::ModelFailed);
        assert_eq!(outcome.exit_code(), 5);
        assert_eq!(outcome.steps, 0);
        assert!(outcome.audit.is_none());
        assert_eq!(outcome.events[1].kind, "model-error");
        assert!(outcome.events[1].detail.contains("boom"));
    }

    #[test]
    fn a_scripted_failure_in_the_middle_ends_the_session() {
        let outcome = run_on(
            "clean",
            "note about to fail\nerror simulated provider failure\n",
            SessionConfig::default(),
        );
        assert_eq!(outcome.phase, Phase::ModelFailed);
        assert_eq!(outcome.steps, 1, "only the accepted note counts");
        assert!(outcome.audit.is_none());
        let detail = &outcome.events[3].detail;
        assert!(detail.contains("simulated-failure"), "{detail}");
    }

    #[test]
    fn an_exhausted_script_is_a_model_error() {
        let outcome = run_on("clean", "note only one\n", SessionConfig::default());
        assert_eq!(outcome.phase, Phase::ModelFailed);
        assert_eq!(outcome.steps, 1);
        assert!(outcome.events[3].detail.contains("script-exhausted"));
    }

    #[test]
    fn a_malformed_decision_is_rejected() {
        let outcome = run_on(
            "clean",
            "request-quality-check\nconclude banana\n",
            SessionConfig::default(),
        );
        assert_eq!(outcome.phase, Phase::ActionRejected);
        assert!(outcome.audit.is_some());
        assert!(outcome.conclusion.is_none());
    }

    #[test]
    fn the_observer_sees_every_step_and_can_cancel() {
        struct CancelAfter {
            token: CancelToken,
            after: u32,
            seen: Vec<u32>,
        }
        impl StepObserver for CancelAfter {
            fn on_step(&mut self, step: u32, _phase: Phase) {
                self.seen.push(step);
                if step >= self.after {
                    self.token.cancel();
                }
            }
        }
        let config = SessionConfig::default();
        let mut observer = CancelAfter {
            token: config.cancel.clone(),
            after: 1,
            seen: Vec::new(),
        };
        let mut model = ScriptedMockModel::default_model();
        let outcome = run_session(&target("clean"), &config, &mut model, &mut observer);
        assert_eq!(observer.seen, vec![1]);
        assert_eq!(outcome.phase, Phase::Cancelled);
        assert_eq!(outcome.steps, 1);
        assert!(
            outcome.audit.is_none(),
            "cancellation must prevent the audit"
        );
    }

    #[test]
    fn providers_are_interchangeable_and_observe_real_coverage() {
        use crate::mock_model::ObservingMockModel;

        // issues/src/lib.rs fits in 110 bytes, the Java and TS files do not.
        for (name, limit, claim, complete, exit) in [
            ("clean", 1024, Claim::Clean, true, 0),
            ("issues", 1024, Claim::IssuesFound, true, 1),
            ("clean", 8, Claim::Incomplete, false, 3),
            ("issues", 110, Claim::IssuesFound, false, 1),
        ] {
            let target = target(name);
            let config = SessionConfig {
                scan: ScanOptions {
                    max_file_size: limit,
                },
                ..SessionConfig::default()
            };
            let expected = run_audit(&target, &config.scan);
            let mut scripted = ScriptedMockModel::default_model();
            let providers: [(&mut dyn DecisionProvider, &str, u32); 2] = [
                (&mut scripted, "scripted-mock", 3),
                (&mut ObservingMockModel, "observing-mock", 2),
            ];
            for (provider, id, steps) in providers {
                let session = run_session(&target, &config, provider, &mut NoObserver);
                assert_eq!(session.model.id, id);
                assert!(session.model.simulated);
                assert_eq!(session.steps, steps);
                assert_eq!(session.exit_code(), exit);
                assert_eq!(session.complete(), complete);
                assert_eq!(session.audit.as_ref(), Some(&expected));
                let conclusion = session.conclusion.unwrap();
                assert_eq!(conclusion.claim, claim);
                assert!(conclusion.summary.contains(&format!("complete={complete}")));
                if id == "observing-mock" {
                    assert_eq!(session.events[3].from, Some("check-completed"));
                    assert!(
                        session.events[3]
                            .detail
                            .starts_with(&format!("conclude {}:", claim.as_str()))
                    );
                }
            }
        }
    }

    #[test]
    fn library_budget_is_bounded_even_without_cli_validation() {
        let config = SessionConfig {
            max_steps: u32::MAX,
            ..SessionConfig::default()
        };
        let mut provider = ScriptedMockModel::from_script_text("file", &"note again\n".repeat(65));
        let outcome = run_session(&target("clean"), &config, &mut provider, &mut NoObserver);
        assert_eq!(outcome.phase, Phase::StepBudgetExhausted);
        assert_eq!(
            (outcome.max_steps, outcome.steps, provider.consumed()),
            (64, 64, 64)
        );
        assert!(!outcome.complete());
        assert!(outcome.audit.is_none());
    }

    #[test]
    fn cancellation_during_the_final_decision_preserves_only_the_evidence() {
        struct CancelOnFeedback(CancelToken);
        impl DecisionProvider for CancelOnFeedback {
            fn info(&self) -> ModelInfo {
                ModelInfo {
                    id: "feedback-mock",
                    source: "custom",
                    simulated: true,
                    script_entries: 0,
                }
            }
            fn decide(&mut self, request: &ModelRequest<'_>) -> Result<Decision, ModelError> {
                if let Some(observation) = request.observation {
                    assert_eq!(request.phase, Phase::CheckCompleted);
                    assert_eq!((observation.findings, observation.files_checked), (3, 3));
                    self.0.cancel();
                    return Ok(Decision::Conclude {
                        claim: Claim::Observed,
                        summary: String::new(),
                    });
                }
                Ok(Decision::RequestQualityCheck {
                    target_override: None,
                })
            }
        }
        let config = SessionConfig::default();
        let mut provider = CancelOnFeedback(config.cancel.clone());
        let outcome = run_session(&target("issues"), &config, &mut provider, &mut NoObserver);
        assert_eq!((outcome.phase, outcome.steps), (Phase::Cancelled, 2));
        assert!(!outcome.complete());
        assert!(outcome.audit.unwrap().complete);
        assert!(outcome.conclusion.is_none());
    }

    #[test]
    fn session_config_defaults_are_stable() {
        let config = SessionConfig::default();
        assert_eq!(config.max_steps, 8);
        assert_eq!(config.scan, ScanOptions::default());
        assert!(!config.cancel.is_cancelled());
        assert_eq!(MAX_ALLOWED_STEPS, 64);
    }
}
