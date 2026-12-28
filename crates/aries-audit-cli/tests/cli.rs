//! End to end CLI tests: they execute the real `aries-audit` binary.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use aries_audit_core::normalize_path;

const BIN: &str = env!("CARGO_BIN_EXE_aries-audit");

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("workspace root")
}

fn fixture(name: &str) -> PathBuf {
    workspace_root().join("fixtures").join(name)
}

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("failed to execute aries-audit")
}

fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code_of(output: &Output) -> i32 {
    output
        .status
        .code()
        .expect("process was terminated by a signal")
}

/// Temporary directory removed at the end of the test.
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
            "aries-audit-cli-{name}-{}-{stamp}",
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
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// `(relative path, size, modification time)` of every file below `root`.
fn snapshot(root: &Path) -> Vec<(String, u64, u128)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("read dir")
            .map(|entry| entry.expect("dir entry").path())
            .collect();
        entries.sort();
        for path in entries {
            let metadata = fs::symlink_metadata(&path).expect("metadata");
            if metadata.is_dir() {
                stack.push(path);
            } else {
                let modified = metadata
                    .modified()
                    .expect("mtime")
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("mtime after epoch")
                    .as_nanos();
                out.push((normalize_path(&path), metadata.len(), modified));
            }
        }
    }
    out.sort();
    out
}

const GOLDEN_ISSUES_JSON: &str = r#"{
  "schema_version": 1,
  "tool": {
    "name": "aries-audit",
    "version": "0.1.0"
  },
  "target": {
    "root": "{root}",
    "relative_path_style": "forward-slash"
  },
  "outcome": "issues-found",
  "complete": true,
  "stats": {
    "files_discovered": 3,
    "files_checked": 3,
    "files_skipped": 0,
    "files_not_source": 0,
    "findings": 3,
    "errors": 0,
    "rules_evaluated": 2
  },
  "rules": [
    {
      "id": "QA001",
      "severity": "low",
      "summary": "line ends with trailing whitespace"
    },
    {
      "id": "QA002",
      "severity": "low",
      "summary": "file does not end with a newline"
    }
  ],
  "findings": [
    {
      "file": "java/Bad.java",
      "line": 6,
      "column": null,
      "rule_id": "QA002",
      "severity": "low",
      "message": "file does not end with a newline"
    },
    {
      "file": "src/lib.rs",
      "line": 3,
      "column": 10,
      "rule_id": "QA001",
      "severity": "low",
      "message": "line ends with 3 trailing whitespace character(s)"
    },
    {
      "file": "web/index.ts",
      "line": 3,
      "column": 24,
      "rule_id": "QA001",
      "severity": "low",
      "message": "line ends with 1 trailing whitespace character(s)"
    }
  ],
  "skipped": [],
  "errors": [],
  "ignored_directories": [".git", "node_modules", "target"]
}
"#;

#[test]
fn help_exits_zero_and_documents_the_contract() {
    let output = run(&["--help"]);
    assert_eq!(code_of(&output), 0);
    let stdout = stdout_of(&output);
    for needle in [
        "aries-audit review <path>",
        "--format <text|json>",
        "--max-file-size",
        "EXIT CODES:",
        "QA001",
        "QA002",
        ".git, node_modules, target",
    ] {
        assert!(stdout.contains(needle), "help is missing {needle}");
    }
    assert!(stderr_of(&output).is_empty());

    let review_help = run(&["review", "--help"]);
    assert_eq!(code_of(&review_help), 0);
    assert_eq!(stdout_of(&review_help), stdout);
}

#[test]
fn version_exits_zero() {
    let output = run(&["--version"]);
    assert_eq!(code_of(&output), 0);
    assert_eq!(stdout_of(&output), "aries-audit 0.1.0\n");

    let short = run(&["-V"]);
    assert_eq!(code_of(&short), 0);
    assert_eq!(stdout_of(&short), "aries-audit 0.1.0\n");
}

#[test]
fn no_arguments_is_a_usage_error() {
    let output = run(&[]);
    assert_eq!(code_of(&output), 2);
    assert!(stdout_of(&output).is_empty());
    assert!(stderr_of(&output).contains("missing command"));
    assert!(stderr_of(&output).contains("hint:"));
}

#[test]
fn json_report_matches_the_golden_document() {
    let target = fixture("issues");
    let output = run(&[
        "review",
        target.to_str().expect("utf-8 path"),
        "--format",
        "json",
    ]);
    assert_eq!(code_of(&output), 1);
    assert!(stderr_of(&output).is_empty());

    let expected = GOLDEN_ISSUES_JSON.replace(
        "{root}",
        &normalize_path(&target.canonicalize().expect("canonical fixture")),
    );
    assert_eq!(stdout_of(&output), expected);
}

#[test]
fn text_is_the_default_format() {
    let target = fixture("issues");
    let output = run(&["review", target.to_str().expect("utf-8 path")]);
    assert_eq!(code_of(&output), 1);
    let stdout = stdout_of(&output);
    assert!(stdout.contains("findings (3):"));
    assert!(stdout.contains(
        "  src/lib.rs:3:10  QA001 low  line ends with 3 trailing whitespace character(s)"
    ));
    assert!(stdout.contains(
        "summary: discovered=3 checked=3 skipped=0 not_source=0 findings=3 errors=0 rules=2"
    ));
    assert!(stdout.contains("outcome: issues-found (complete=true)"));

    let explicit = run(&[
        "review",
        target.to_str().expect("utf-8 path"),
        "--format",
        "text",
    ]);
    assert_eq!(stdout_of(&explicit), stdout);
}

#[test]
fn json_output_is_byte_stable_across_runs() {
    let target = fixture("issues");
    let path = target.to_str().expect("utf-8 path");
    let first = run(&["review", path, "--format", "json"]);
    let second = run(&["review", path, "--format", "json"]);
    assert_eq!(code_of(&first), 1);
    assert_eq!(code_of(&second), 1);
    assert!(!first.stdout.is_empty());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn clean_fixture_exits_zero() {
    let target = fixture("clean");
    let output = run(&[
        "review",
        target.to_str().expect("utf-8 path"),
        "--format",
        "json",
    ]);
    assert_eq!(code_of(&output), 0);
    let stdout = stdout_of(&output);
    assert!(stdout.contains("\"outcome\": \"clean\""));
    assert!(stdout.contains("\"complete\": true"));
    assert!(stdout.contains("\"findings\": []"));
}

#[test]
fn ignored_directories_fixture_is_clean() {
    let target = fixture("ignored-dirs");
    let output = run(&[
        "review",
        target.to_str().expect("utf-8 path"),
        "--format",
        "json",
    ]);
    assert_eq!(code_of(&output), 0);
    let stdout = stdout_of(&output);
    assert!(stdout.contains("\"outcome\": \"clean\""));
    assert!(stdout.contains("\"files_discovered\": 1"));
    assert!(stdout.contains("\"findings\": []"));
}

#[test]
fn missing_target_path_is_rejected() {
    let missing = std::env::temp_dir().join("aries-audit-cli-no-such-dir");
    let output = run(&[
        "review",
        missing.to_str().expect("utf-8 path"),
        "--format",
        "json",
    ]);
    assert_eq!(code_of(&output), 2);
    assert!(stdout_of(&output).is_empty(), "no report may be written");
    let stderr = stderr_of(&output);
    assert!(stderr.contains("error: target path does not exist"));
    assert!(stderr.contains("path-not-found"));
}

#[test]
fn file_target_is_rejected() {
    let file = fixture("clean").join("src").join("main.rs");
    let output = run(&["review", file.to_str().expect("utf-8 path")]);
    assert_eq!(code_of(&output), 2);
    assert!(stdout_of(&output).is_empty());
    assert!(stderr_of(&output).contains("is not a directory"));
    assert!(stderr_of(&output).contains("not-a-directory"));
}

#[test]
fn invalid_options_are_rejected() {
    let target = fixture("clean");
    let path = target.to_str().expect("utf-8 path");

    let unknown = run(&["review", path, "--nope"]);
    assert_eq!(code_of(&unknown), 2);
    assert!(stderr_of(&unknown).contains("unknown option: --nope"));

    let bad_format = run(&["review", path, "--format", "xml"]);
    assert_eq!(code_of(&bad_format), 2);
    assert!(stderr_of(&bad_format).contains("unsupported format: xml"));

    let bad_size = run(&["review", path, "--max-file-size", "0"]);
    assert_eq!(code_of(&bad_size), 2);
    assert!(stderr_of(&bad_size).contains("--max-file-size"));

    let no_target = run(&["review", "--format", "json"]);
    assert_eq!(code_of(&no_target), 2);
    assert!(stderr_of(&no_target).contains("requires a target directory"));

    let unknown_command = run(&["scan", path]);
    assert_eq!(code_of(&unknown_command), 2);
    assert!(stderr_of(&unknown_command).contains("unknown command: scan"));
}

#[test]
fn incomplete_scan_exits_three_and_says_so() {
    let tree = TempTree::new("incomplete");
    tree.write("notes.txt", "not a source file\n");
    tree.write("ok.rs", "fn main() {}\n");
    fs::write(tree.path().join("blob.rs"), [0xff, 0xfe, 0x00]).expect("write binary file");

    let output = run(&[
        "review",
        tree.path().to_str().expect("utf-8 path"),
        "--format",
        "json",
    ]);
    assert_eq!(code_of(&output), 3);
    let stdout = stdout_of(&output);
    assert!(stdout.contains("\"outcome\": \"incomplete\""));
    assert!(stdout.contains("\"complete\": false"));
    assert!(stdout.contains("\"reason\": \"invalid-utf8\""));
    assert!(stdout.contains("\"files_not_source\": 1"));
    assert!(stdout.contains("\"files_skipped\": 1"));
    assert!(stdout.contains("\"files_checked\": 1"));
    assert!(stdout.contains("\"findings\": []"));
}

#[test]
fn chinese_and_space_paths_are_audited() {
    let tree = TempTree::new("cn");
    let dir = tree.path().join("审计 样例 空格");
    fs::create_dir_all(&dir).expect("create cn dir");
    fs::write(dir.join("缺陷 文件.rs"), "fn main() {   \n}\n").expect("write cn file");

    let output = run(&[
        "review",
        dir.to_str().expect("utf-8 path"),
        "--format",
        "json",
    ]);
    assert_eq!(code_of(&output), 1);
    let stdout = stdout_of(&output);
    assert!(
        stdout.contains("\"file\": \"缺陷 文件.rs\""),
        "report: {stdout}"
    );
    assert!(
        stdout.contains("审计 样例 空格"),
        "root must be reported verbatim: {stdout}"
    );
    assert!(stdout.contains("\"rule_id\": \"QA001\""));
    assert!(stdout.contains("\"findings\": 1"));
}

#[test]
fn read_only_files_are_audited_and_left_untouched() {
    let tree = TempTree::new("readonly");
    let file = tree.write("frozen/main.rs", "fn main() {   \n}\n");
    let original_perms = fs::metadata(&file).expect("metadata").permissions();
    let mut read_only_perms = original_perms.clone();
    read_only_perms.set_readonly(true);
    fs::set_permissions(&file, read_only_perms).expect("make read-only");

    let before = snapshot(tree.path());
    let output = run(&[
        "review",
        tree.path().to_str().expect("utf-8 path"),
        "--format",
        "json",
    ]);
    let after = snapshot(tree.path());

    assert_eq!(code_of(&output), 1);
    assert!(stdout_of(&output).contains("\"file\": \"frozen/main.rs\""));
    assert_eq!(before, after, "the audit must not modify the target tree");
    assert_eq!(
        fs::read_to_string(&file).expect("read back"),
        "fn main() {   \n}\n"
    );

    fs::set_permissions(&file, original_perms).expect("restore original permissions");
}

#[test]
fn relative_and_absolute_targets_produce_the_same_report() {
    let absolute = fixture("issues");
    let relative = PathBuf::from("fixtures").join("issues");
    let absolute_output = run(&[
        "review",
        absolute.to_str().expect("utf-8 path"),
        "--format",
        "json",
    ]);
    let relative_output = Command::new(BIN)
        .args([
            "review",
            relative.to_str().expect("utf-8 path"),
            "--format",
            "json",
        ])
        .current_dir(workspace_root())
        .output()
        .expect("run with relative target");

    assert_eq!(code_of(&absolute_output), 1);
    assert_eq!(code_of(&relative_output), 1);
    assert_eq!(absolute_output.stdout, relative_output.stdout);
}

#[test]
fn max_file_size_option_skips_large_files() {
    let tree = TempTree::new("maxsize");
    tree.write("small.rs", "fn main() {}\n");
    tree.write("large.rs", &"a".repeat(128));

    let output = run(&[
        "review",
        tree.path().to_str().expect("utf-8 path"),
        "--format",
        "json",
        "--max-file-size",
        "64",
    ]);
    assert_eq!(code_of(&output), 3);
    let stdout = stdout_of(&output);
    assert!(stdout.contains("\"reason\": \"too-large\""));
    assert!(stdout.contains("\"files_checked\": 1"));
    assert!(stdout.contains("\"files_skipped\": 1"));
}
