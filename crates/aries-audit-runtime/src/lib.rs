//! Aries Audit runtime: a controlled, independent, testable agent loop.
//!
//! Stage 2 scope — deliberately small:
//!
//! ```text
//! decision provider -> explicit state machine -> policy gate
//!                   -> deterministic core audit (read only) -> terminal state
//! ```
//!
//! What this crate does:
//!
//! * exposes a replaceable [`DecisionProvider`] interface (plain data in, plain
//!   data out) with two offline mocks:
//!   [`ScriptedMockModel`] and [`ObservingMockModel`];
//! * drives a loop with explicit [`Phase`] states and one pure transition
//!   function [`plan_step`] that also performs the authorization checks;
//! * stops on success ([`Phase::Concluded`]), cancel, step budget, provider
//!   error, unauthorized action, illegal transition or unsupported conclusion;
//! * really executes the stage 1 read-only audit exactly once and consumes its
//!   report before it is allowed to conclude.
//!
//! What this crate never does: open a socket, spawn a process, write to the
//! audited tree, execute a model supplied command, follow a model supplied path
//! or let a model claim "no problems" without an executed check.

pub mod decision;
pub mod mock_model;
pub mod phase;
pub mod policy;
pub mod render;
pub mod session;

pub use decision::{
    Claim, Decision, DecisionProvider, ModelError, ModelInfo, ModelRequest, Observation, TokenUsage,
};
pub use mock_model::{
    DEFAULT_SCRIPT_TEXT, ObservingMockModel, ScriptedMockModel, ScriptedStep, parse_script,
};
pub use phase::{Phase, Plan, plan_step};
pub use policy::{
    ALLOWED_EXTERNAL_TOOLS, ClaimRejection, Facts, target_override_is_authorized, tool_is_allowed,
    validate_claim,
};
pub use render::{render_session_json, render_session_text};
pub use session::{
    COMMAND_LABEL, CancelToken, DEFAULT_MAX_STEPS, Event, MAX_ALLOWED_STEPS, NoObserver,
    SESSION_SCHEMA_VERSION, SIMULATION_NOTE, SessionConfig, SessionOutcome, StepObserver,
    run_session,
};
