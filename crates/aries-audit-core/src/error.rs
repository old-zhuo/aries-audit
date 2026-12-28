//! Errors that stop an audit before any report can be produced.
//!
//! Everything that happens *inside* an otherwise valid target (an unreadable
//! sub-directory, an oversized file, ...) is recorded in the report instead of
//! aborting the run, so that a partially checked tree is never reported as
//! clean.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// Fatal audit error: the run produced no report.
#[derive(Debug)]
pub enum AuditError {
    /// The caller supplied an unusable target argument (empty, NUL, ...).
    InvalidInput { detail: String },
    /// The target path does not exist.
    PathNotFound { path: PathBuf },
    /// The target path exists but is not a directory.
    NotADirectory { path: PathBuf },
    /// The target path exists but could not be resolved or inspected.
    RootUnreadable { path: PathBuf, source: io::Error },
}

impl AuditError {
    /// Stable machine-readable error kind used in diagnostics and tests.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InvalidInput { .. } => "invalid-input",
            Self::PathNotFound { .. } => "path-not-found",
            Self::NotADirectory { .. } => "not-a-directory",
            Self::RootUnreadable { .. } => "root-unreadable",
        }
    }
}

impl fmt::Display for AuditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput { detail } => write!(f, "invalid input: {detail}"),
            Self::PathNotFound { path } => {
                write!(f, "target path does not exist: {}", path.display())
            }
            Self::NotADirectory { path } => {
                write!(f, "target path is not a directory: {}", path.display())
            }
            Self::RootUnreadable { path, source } => {
                write!(
                    f,
                    "target path cannot be read: {} ({source})",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for AuditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::RootUnreadable { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_texts_are_stable() {
        let missing = AuditError::PathNotFound {
            path: PathBuf::from("C:/missing"),
        };
        assert_eq!(missing.kind(), "path-not-found");
        assert_eq!(
            missing.to_string(),
            "target path does not exist: C:/missing"
        );

        let file = AuditError::NotADirectory {
            path: PathBuf::from("C:/file.rs"),
        };
        assert_eq!(file.kind(), "not-a-directory");
        assert!(file.to_string().contains("is not a directory"));

        let empty = AuditError::InvalidInput {
            detail: "target path is empty".to_string(),
        };
        assert_eq!(empty.kind(), "invalid-input");
    }
}
