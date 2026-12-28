//! Audit orchestration: enumeration -> file reading -> rules -> report.

use std::fs;
use std::io::Read as _;
use std::path::Path;

use crate::input::Target;
use crate::model::{AuditReport, ErrorEntry, Outcome, SkippedEntry, Stats};
use crate::rules::{self, FileContext};
use crate::walker::{self, IGNORED_DIRECTORIES};

/// Version of the JSON report schema.
pub const SCHEMA_VERSION: u32 = 1;

/// Default upper bound for a single file, in bytes.
pub const DEFAULT_MAX_FILE_SIZE: u64 = 1_048_576;

/// Tool name recorded in reports.
pub const TOOL_NAME: &str = "aries-audit";

/// Tunable scan limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanOptions {
    /// Files larger than this many bytes are skipped and reported.
    pub max_file_size: u64,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            max_file_size: DEFAULT_MAX_FILE_SIZE,
        }
    }
}

/// Why a single file could not be turned into rule input.
#[derive(Debug)]
enum ReadFailure {
    TooLarge { size: u64 },
    InvalidUtf8 { offset: usize },
    Io { message: String },
}

/// Run a complete audit over `target`.
///
/// This function never writes to the filesystem and never panics on bad input:
/// every per-file problem ends up in `skipped`, every structural problem ends
/// up in `errors`, and the outcome is `incomplete` whenever either list holds
/// something that is not a documented policy skip.
pub fn run_audit(target: &Target, options: &ScanOptions) -> AuditReport {
    let walked = walker::walk(&target.canonical_root);
    let rule_set = rules::default_rules();

    let mut findings = Vec::new();
    let mut skipped: Vec<SkippedEntry> = walked.skipped;
    let mut errors: Vec<ErrorEntry> = walked.errors;
    let mut files_checked = 0usize;

    for file in &walked.files {
        match read_source(&file.abs_path, options.max_file_size) {
            Ok(text) => {
                files_checked += 1;
                let context = FileContext {
                    rel_path: &file.rel_path,
                    text: &text,
                };
                findings.extend(rules::evaluate(&rule_set, &context));
            }
            Err(ReadFailure::TooLarge { size }) => skipped.push(SkippedEntry {
                path: file.rel_path.clone(),
                reason: "too-large",
                detail: format!(
                    "file is {size} bytes, the limit is {} bytes",
                    options.max_file_size
                ),
            }),
            Err(ReadFailure::InvalidUtf8 { offset }) => skipped.push(SkippedEntry {
                path: file.rel_path.clone(),
                reason: "invalid-utf8",
                detail: format!("file is not valid UTF-8 (first bad byte at offset {offset})"),
            }),
            Err(ReadFailure::Io { message }) => skipped.push(SkippedEntry {
                path: file.rel_path.clone(),
                reason: "unreadable",
                detail: message,
            }),
        }
    }

    skipped.sort_by(|a, b| (a.path.as_str(), a.reason).cmp(&(b.path.as_str(), b.reason)));
    errors.sort_by(|a, b| (a.path.as_str(), a.kind).cmp(&(b.path.as_str(), b.kind)));

    let unchecked = skipped
        .iter()
        .filter(|entry| !entry.is_policy_skip())
        .count();
    let complete = unchecked == 0 && errors.is_empty();

    let outcome = if !findings.is_empty() {
        Outcome::IssuesFound
    } else if !complete {
        Outcome::Incomplete
    } else {
        Outcome::Clean
    };

    let mut report = AuditReport {
        schema_version: SCHEMA_VERSION,
        tool_name: TOOL_NAME,
        tool_version: crate::VERSION,
        root: target.display_root.clone(),
        outcome,
        complete,
        stats: Stats {
            files_discovered: walked.files.len(),
            files_checked,
            files_skipped: skipped.len(),
            files_not_source: walked.files_not_source,
            findings: findings.len(),
            errors: errors.len(),
            rules_evaluated: rule_set.len(),
        },
        rules: rules::rule_infos(&rule_set),
        findings,
        skipped,
        errors,
        ignored_directories: IGNORED_DIRECTORIES.to_vec(),
    };
    report.sort_findings();
    report
}

/// Read a candidate file as UTF-8 text, enforcing the size limit before and
/// after the read.
fn read_source(path: &Path, limit: u64) -> Result<String, ReadFailure> {
    let metadata = fs::metadata(path).map_err(|err| ReadFailure::Io {
        message: err.to_string(),
    })?;
    let size = metadata.len();
    if size > limit {
        return Err(ReadFailure::TooLarge { size });
    }

    let file = fs::File::open(path).map_err(|err| ReadFailure::Io {
        message: err.to_string(),
    })?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| ReadFailure::Io {
            message: err.to_string(),
        })?;
    if bytes.len() as u64 > limit {
        return Err(ReadFailure::TooLarge {
            size: bytes.len() as u64,
        });
    }

    match String::from_utf8(bytes) {
        Ok(text) => Ok(text),
        Err(err) => Err(ReadFailure::InvalidUtf8 {
            offset: err.utf8_error().valid_up_to(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_limit_is_one_mebibyte() {
        assert_eq!(ScanOptions::default().max_file_size, DEFAULT_MAX_FILE_SIZE);
        assert_eq!(DEFAULT_MAX_FILE_SIZE, 1_048_576);
    }

    #[test]
    fn read_source_reports_missing_file_as_io_failure() {
        let missing = std::env::temp_dir().join("aries-audit-missing-source.rs");
        match read_source(&missing, DEFAULT_MAX_FILE_SIZE) {
            Err(ReadFailure::Io { message }) => assert!(!message.is_empty()),
            other => panic!("expected io failure, got {other:?}"),
        }
    }

    #[test]
    fn read_source_enforces_the_size_limit() {
        let file = std::env::temp_dir().join("aries-audit-size-limit-source.rs");
        fs::write(&file, b"0123456789").expect("write temp file");
        match read_source(&file, 4) {
            Err(ReadFailure::TooLarge { size }) => assert_eq!(size, 10),
            other => panic!("expected too-large, got {other:?}"),
        }
        let _ = fs::remove_file(&file);
    }

    #[test]
    fn read_source_rejects_invalid_utf8() {
        let file = std::env::temp_dir().join("aries-audit-invalid-utf8-source.rs");
        fs::write(&file, [0xff, 0xfe, b'a']).expect("write temp file");
        match read_source(&file, DEFAULT_MAX_FILE_SIZE) {
            Err(ReadFailure::InvalidUtf8 { offset }) => assert_eq!(offset, 0),
            other => panic!("expected invalid-utf8, got {other:?}"),
        }
        let _ = fs::remove_file(&file);
    }
}
