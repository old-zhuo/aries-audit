//! Deterministic, read-only directory enumeration.
//!
//! Guarantees:
//!
//! * Children of every directory are visited in a stable, sorted order, and the
//!   final file list is sorted again by relative path.
//! * `.git`, `node_modules` and `target` are never entered.
//! * Symbolic links and Windows directory junctions are never followed, so the
//!   walk cannot escape the audited root.
//! * Depth is capped, so pathological trees terminate.

use std::fs;
use std::path::{Path, PathBuf};

use crate::model::{ErrorEntry, SkippedEntry};

/// Directory names that are never traversed.
pub const IGNORED_DIRECTORIES: [&str; 3] = [".git", "node_modules", "target"];

/// Maximum directory depth below the audited root.
pub const MAX_DEPTH: usize = 64;

/// File extensions that are treated as auditable source files.
pub const SOURCE_EXTENSIONS: [&str; 3] = ["java", "rs", "ts"];

/// A source file that is a candidate for rule evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateFile {
    /// Path relative to the target root, always `/` separated.
    pub rel_path: String,
    /// Absolute path used for reading.
    pub abs_path: PathBuf,
}

/// Result of enumerating a target root.
#[derive(Debug, Clone, Default)]
pub struct WalkResult {
    pub files: Vec<CandidateFile>,
    pub skipped: Vec<SkippedEntry>,
    pub errors: Vec<ErrorEntry>,
    pub files_not_source: usize,
}

/// Enumerate `root` deterministically.
pub fn walk(root: &Path) -> WalkResult {
    let mut out = WalkResult::default();
    walk_dir(root, "", 0, &mut out);
    out.files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out.skipped
        .sort_by(|a, b| (a.path.as_str(), a.reason).cmp(&(b.path.as_str(), b.reason)));
    out.errors
        .sort_by(|a, b| (a.path.as_str(), a.kind).cmp(&(b.path.as_str(), b.kind)));
    out
}

/// `true` for directory names that are excluded by policy.
pub fn is_ignored_directory(name: &str) -> bool {
    IGNORED_DIRECTORIES
        .iter()
        .any(|ignored| name.eq_ignore_ascii_case(ignored))
}

/// `true` for file names with a supported source extension.
pub fn is_source_file(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => SOURCE_EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known)),
        _ => false,
    }
}

fn join_rel(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

fn display_rel(rel_prefix: &str) -> String {
    if rel_prefix.is_empty() {
        ".".to_string()
    } else {
        rel_prefix.to_string()
    }
}

fn walk_dir(dir: &Path, rel_prefix: &str, depth: usize, out: &mut WalkResult) {
    if depth > MAX_DEPTH {
        out.errors.push(ErrorEntry {
            path: display_rel(rel_prefix),
            kind: "depth-limit",
            message: format!("directory depth exceeds {MAX_DEPTH}; subtree was not scanned"),
        });
        return;
    }

    let read = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(err) => {
            out.errors.push(ErrorEntry {
                path: display_rel(rel_prefix),
                kind: "directory-unreadable",
                message: err.to_string(),
            });
            return;
        }
    };

    let mut children: Vec<(String, PathBuf)> = Vec::new();
    for entry in read {
        match entry {
            Ok(entry) => {
                let name = entry.file_name().to_string_lossy().into_owned();
                children.push((name, entry.path()));
            }
            Err(err) => out.errors.push(ErrorEntry {
                path: display_rel(rel_prefix),
                kind: "directory-entry-unreadable",
                message: err.to_string(),
            }),
        }
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in children {
        let rel = join_rel(rel_prefix, &name);
        if is_ignored_directory(&name) {
            continue;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(err) => {
                out.errors.push(ErrorEntry {
                    path: rel,
                    kind: "metadata-unreadable",
                    message: err.to_string(),
                });
                continue;
            }
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            // Covers both symlinks and Windows directory junctions: the link
            // itself is never followed, so enumeration stays inside the root.
            out.skipped.push(SkippedEntry {
                path: rel,
                reason: "link",
                detail: "symbolic link or directory junction is not followed".to_string(),
            });
            continue;
        }
        if file_type.is_dir() {
            walk_dir(&path, &rel, depth + 1, out);
            continue;
        }
        if !file_type.is_file() {
            out.skipped.push(SkippedEntry {
                path: rel,
                reason: "not-regular-file",
                detail: "entry is neither a regular file nor a directory".to_string(),
            });
            continue;
        }
        if is_source_file(&name) {
            out.files.push(CandidateFile {
                rel_path: rel,
                abs_path: path,
            });
        } else {
            out.files_not_source += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_file_detection_is_case_insensitive() {
        assert!(is_source_file("main.rs"));
        assert!(is_source_file("App.TS"));
        assert!(is_source_file("Greeter.java"));
        assert!(!is_source_file(".rs"));
        assert!(!is_source_file("readme.md"));
        assert!(!is_source_file("noextension"));
    }

    #[test]
    fn ignored_directories_match_case_insensitively() {
        assert!(is_ignored_directory(".git"));
        assert!(is_ignored_directory("node_modules"));
        assert!(is_ignored_directory("Target"));
        assert!(!is_ignored_directory("src"));
    }

    #[test]
    fn walk_of_missing_directory_reports_error_instead_of_panicking() {
        let missing = std::env::temp_dir().join("aries-audit-walk-missing-dir");
        let result = walk(&missing);
        assert!(result.files.is_empty());
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, "directory-unreadable");
        assert_eq!(result.errors[0].path, ".");
    }

    #[test]
    fn join_rel_uses_forward_slashes() {
        assert_eq!(join_rel("", "main.rs"), "main.rs");
        assert_eq!(join_rel("src", "main.rs"), "src/main.rs");
        assert_eq!(join_rel("src/a", "b.rs"), "src/a/b.rs");
    }
}
