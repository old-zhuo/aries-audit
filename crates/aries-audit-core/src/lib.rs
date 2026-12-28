//! Aries Audit core library.
//!
//! Stage 1 scope: a deterministic, offline, read-only code quality scan over a
//! local directory tree. The pipeline is:
//!
//! ```text
//! input -> validation -> enumeration -> rules -> structured report -> exit code
//! ```
//!
//! Nothing in this crate writes to the audited tree, spawns processes, opens
//! sockets or reads any environment secret.

pub mod audit;
pub mod error;
pub mod input;
pub mod model;
pub mod report;
pub mod rules;
pub mod walker;

pub use audit::{DEFAULT_MAX_FILE_SIZE, SCHEMA_VERSION, ScanOptions, run_audit};
pub use error::AuditError;
pub use input::{Target, normalize_path, resolve_target};
pub use model::{
    AuditReport, ErrorEntry, Finding, Outcome, RuleInfo, Severity, SkippedEntry, Stats,
};
pub use report::{render_json, render_text};

/// Version of the core crate, kept in lock step with the CLI version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
