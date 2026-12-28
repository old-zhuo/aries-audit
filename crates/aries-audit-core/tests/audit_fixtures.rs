//! Core library integration tests against the checked in fixtures and against
//! temporary trees created per test.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aries_audit_core::{Outcome, ScanOptions, Severity, normalize_path, resolve_target, run_audit};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join(name)
}

/// Temporary directory that is removed when the test finishes.
struct TempTree {
    root: PathBuf,
}

impl TempTree {
    fn new(name: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "aries-audit-core-{name}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create temp tree");
        Self { root }
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, content).expect("write temp file");
        path
    }

    fn write_bytes(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, bytes).expect("write temp file");
        path
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn resolve_target_normalizes_display_root() {
    let target = resolve_target(&fixture("clean")).expect("fixture resolves");
    assert!(target.display_root.ends_with("fixtures/clean"));
    assert!(!target.display_root.contains('\\'));
    assert!(!target.display_root.starts_with(r"\\?\"));
    assert_eq!(target.display_root, normalize_path(&target.canonical_root));
}

#[test]
fn issues_fixture_produces_the_expected_findings() {
    let target = resolve_target(&fixture("issues")).expect("fixture resolves");
    let report = run_audit(&target, &ScanOptions::default());

    assert_eq!(report.outcome, Outcome::IssuesFound);
    assert_eq!(report.outcome.exit_code(), 1);
    assert!(report.complete);
    assert_eq!(report.stats.files_discovered, 3);
    assert_eq!(report.stats.files_checked, 3);
    assert_eq!(report.stats.files_skipped, 0);
    assert_eq!(report.stats.files_not_source, 0);
    assert_eq!(report.stats.findings, 3);
    assert_eq!(report.stats.errors, 0);
    assert_eq!(report.stats.rules_evaluated, 2);
    assert_eq!(report.stats.rules_evaluated, report.rules.len());
    assert!(report.skipped.is_empty());
    assert!(report.errors.is_empty());

    let summary: Vec<(&str, usize, Option<usize>, &str, Severity)> = report
        .findings
        .iter()
        .map(|f| (f.file.as_str(), f.line, f.column, f.rule_id, f.severity))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("java/Bad.java", 6, None, "QA002", Severity::Low),
            ("src/lib.rs", 3, Some(10), "QA001", Severity::Low),
            ("web/index.ts", 3, Some(24), "QA001", Severity::Low),
        ]
    );
    assert_eq!(
        report.findings[1].message,
        "line ends with 3 trailing whitespace character(s)"
    );
    assert_eq!(
        report.findings[2].message,
        "line ends with 1 trailing whitespace character(s)"
    );
}

#[test]
fn clean_fixture_has_no_findings_and_exit_code_zero() {
    let target = resolve_target(&fixture("clean")).expect("fixture resolves");
    let report = run_audit(&target, &ScanOptions::default());

    assert_eq!(report.outcome, Outcome::Clean);
    assert_eq!(report.outcome.exit_code(), 0);
    assert!(report.complete);
    assert_eq!(report.stats.files_discovered, 3);
    assert_eq!(report.stats.files_checked, 3);
    assert!(report.findings.is_empty());
}

#[test]
fn ignored_directories_fixture_checks_only_real_sources() {
    let target = resolve_target(&fixture("ignored-dirs")).expect("fixture resolves");
    let report = run_audit(&target, &ScanOptions::default());

    assert_eq!(report.outcome, Outcome::Clean);
    assert_eq!(report.stats.files_discovered, 1);
    assert_eq!(report.stats.files_checked, 1);
    assert!(report.findings.is_empty());
    assert_eq!(
        report.ignored_directories,
        vec![".git", "node_modules", "target"]
    );
}

#[test]
fn missing_directory_is_an_error_not_a_clean_report() {
    let missing = std::env::temp_dir().join("aries-audit-core-no-such-dir");
    let error = resolve_target(&missing).expect_err("missing dir must fail");
    assert_eq!(error.kind(), "path-not-found");
}

#[test]
fn ignored_directories_and_junctions_stay_out_of_scope() {
    let tree = TempTree::new("policy");
    tree.write("src/real.rs", "fn main() {}\n");
    tree.write(".git/hooks/pre-commit.rs", "let bad = 1;   \n");
    tree.write("node_modules/pkg/index.ts", "export const a = 1;   \n");
    tree.write("target/debug/gen.rs", "pub fn g() {}   \n");
    tree.write("README.md", "# not a source file\n");

    let outside = TempTree::new("outside");
    outside.write("leak.ts", "export const leaked = 1;   \n");

    let link = tree.path().join("linked");
    let junction_created = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(outside.path())
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);

    let target = resolve_target(tree.path()).expect("temp tree resolves");
    let report = run_audit(&target, &ScanOptions::default());

    assert_eq!(report.stats.files_discovered, 1);
    assert_eq!(report.stats.files_checked, 1);
    assert_eq!(report.stats.files_not_source, 1);
    assert!(
        report.findings.is_empty(),
        "nothing in ignored directories or behind the junction may be reported: {:?}",
        report.findings
    );
    assert_eq!(report.outcome, Outcome::Clean);
    assert!(
        report.complete,
        "policy skips must not mark the scan incomplete: {:?}",
        report.skipped
    );

    if junction_created {
        assert_eq!(
            report.stats.files_skipped, 1,
            "skipped: {:?}",
            report.skipped
        );
        assert_eq!(report.skipped[0].path, "linked");
        assert_eq!(report.skipped[0].reason, "link");
    } else {
        eprintln!("note: directory junction could not be created; link assertions skipped");
    }
}

#[test]
fn oversized_and_non_utf8_files_make_the_scan_incomplete() {
    let tree = TempTree::new("limits");
    tree.write("small.rs", "fn main() {}\n");
    tree.write("big.rs", &"a".repeat(64));
    tree.write_bytes("binary.rs", &[0xff, 0xfe, b'a']);

    let target = resolve_target(tree.path()).expect("temp tree resolves");
    let report = run_audit(&target, &ScanOptions { max_file_size: 32 });

    assert_eq!(report.outcome, Outcome::Incomplete);
    assert_eq!(report.outcome.exit_code(), 3);
    assert!(!report.complete);
    assert_eq!(report.stats.files_discovered, 3);
    assert_eq!(report.stats.files_checked, 1);
    assert_eq!(report.stats.files_skipped, 2);
    assert!(report.findings.is_empty());

    let reasons: Vec<(&str, &str)> = report
        .skipped
        .iter()
        .map(|entry| (entry.path.as_str(), entry.reason))
        .collect();
    assert_eq!(
        reasons,
        vec![("big.rs", "too-large"), ("binary.rs", "invalid-utf8")]
    );
    assert!(report.skipped[0].detail.contains("64 bytes"));
}

#[test]
fn findings_take_precedence_over_an_incomplete_scan() {
    let tree = TempTree::new("precedence");
    tree.write("bad.rs", "fn main() {   \n}\n");
    tree.write("big.rs", &"a".repeat(64));

    let target = resolve_target(tree.path()).expect("temp tree resolves");
    let report = run_audit(&target, &ScanOptions { max_file_size: 32 });

    assert_eq!(report.outcome, Outcome::IssuesFound);
    assert_eq!(report.outcome.exit_code(), 1);
    assert!(!report.complete);
    assert_eq!(report.stats.findings, 1);
    assert_eq!(report.stats.files_checked, 1);
    assert_eq!(report.stats.files_skipped, 1);
}

#[test]
fn default_size_limit_is_one_mebibyte() {
    let tree = TempTree::new("default-limit");
    tree.write("huge.rs", &"x".repeat(1_048_577));

    let target = resolve_target(tree.path()).expect("temp tree resolves");
    let report = run_audit(&target, &ScanOptions::default());

    assert_eq!(report.outcome, Outcome::Incomplete);
    assert_eq!(report.stats.files_checked, 0);
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.skipped[0].reason, "too-large");
    assert!(report.skipped[0].detail.contains("1048577 bytes"));
}

#[test]
fn empty_directory_is_clean_but_checks_nothing() {
    let tree = TempTree::new("empty");
    let target = resolve_target(tree.path()).expect("temp tree resolves");
    let report = run_audit(&target, &ScanOptions::default());

    assert_eq!(report.outcome, Outcome::Clean);
    assert_eq!(report.stats.files_discovered, 0);
    assert_eq!(report.stats.files_checked, 0);
    assert!(report.findings.is_empty());
}
