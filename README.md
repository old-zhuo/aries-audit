# Aries Audit

Deterministic, offline, read-only code quality audit for local source trees.
Rust core library + CLI, no third party dependencies.

> **Scope:** [Stage 1](docs/stages/01.md) records the original `review`
> verification under the previous name. [Stage 2](docs/stages/02.md) adds
> `agent demo` with two local **mock** providers and real read-only checks.
> No model service, API key or external tools are involved. This is not a release.

## Contents

- [Requirements](#requirements)
- [Build, format, lint, test](#build-format-lint-test)
- [Commands](#commands)
- [Offline agent demo](#offline-agent-demo)
- [Exit codes](#exit-codes)
- [Report format](#report-format)
- [Rules](#rules)
- [Scope and limits](#scope-and-limits)
- [Reproducible acceptance run](#reproducible-acceptance-run)
- [Project layout](#project-layout)
- [Out of scope](#out-of-scope)

## Requirements

- Rust with edition 2024 support (built and verified with `rustc 1.100.1`,
  `cargo 1.100.1`, `rustfmt 1.11.0-stable`, `clippy 0.1.100`).
- On Windows: the MSVC linker (verified with MSVC 14.44.35207) plus a Windows
  SDK (verified with 10.0.26100.0).
- No crate dependencies: `cargo build` works fully offline. The workspace
  contains no `[dependencies]` beyond the three local crates.

If `cargo` is not on `PATH`, activate an existing toolchain for the current
PowerShell session only (nothing is installed or persisted):

```powershell
. .\scripts\dev-env.ps1
```

The script uses `cargo` from `PATH` when present, otherwise it reuses the
portable toolchain at `%ARIES_TOOLCHAIN%` (default
`D:\program\dev-tools\aries`, containing `rustup`, `cargo`, MSVC and the
Windows SDK) by setting `CARGO_HOME`, `RUSTUP_HOME`, `PATH`, `INCLUDE`, `LIB`
for that session only.

## Build, format, lint, test

```powershell
. .\scripts\dev-env.ps1          # only if cargo is not on PATH
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release --locked
```

The release binary is `target\release\aries-audit.exe`.

## Commands

```text
aries-audit --help
aries-audit --version
aries-audit review <path> [--format <text|json>] [--max-file-size <bytes>]
aries-audit agent demo <path> [--provider <id>] [--script <file>] [--max-steps <n>]
                       [--cancel-after <n>] [--format <text|json>] [--max-file-size <bytes>]
```

| Command / option | Meaning |
| --- | --- |
| `--help`, `-h`, `help` | Print the help text to stdout, exit 0. Also accepted as `review --help`. |
| `--version`, `-V`, `version` | Print `aries-audit 0.1.0`, exit 0. |
| `review <path>` | Audit a local directory in place. Read-only: nothing is written, created or modified in `<path>`. |
| `--format text\|json` | Output format. Default: `text`. |
| `--max-file-size <bytes>` | Skip source files larger than this size. Default: `1048576` (1 MiB). |
| `--` | Everything after it is treated as a positional argument (use it for paths starting with `-`). |

The report is written to **stdout**. Diagnostics (usage errors, invalid target
paths) are written to **stderr** as `error: ...` plus an optional `hint:` line;
in that case stdout stays empty and no report is produced.

Examples:

```powershell
.\target\release\aries-audit.exe review .\fixtures\issues --format json
.\target\release\aries-audit.exe review .\fixtures\clean
.\target\release\aries-audit.exe review C:\work\repo --format json --max-file-size 262144
```

## Offline agent demo

```powershell
$exe = '.\target\release\aries-audit.exe'
& $exe agent demo .\fixtures\clean --format json                          # 0
& $exe agent demo .\fixtures\issues --provider observing-mock --format json # 1
& $exe agent demo .\fixtures\issues --max-file-size 110 --format json      # 1, incomplete coverage
& $exe agent demo .\fixtures\clean --max-file-size 8                       # 3
& $exe agent demo .\fixtures\clean --max-steps 1                           # 4
& $exe agent demo .\fixtures\clean --cancel-after 1                        # 6
```

- `--provider scripted-mock` (default): note → request check → conclude observed.
  `--provider observing-mock`: request check → choose an explicit claim from
  the returned counts and coverage. Both implement `DecisionProvider`. Unknown
  or duplicate providers and `--script` with `observing-mock` fail with code 2;
  there is no fallback.
- `--script <file>` supplies **data**, not executable code. Use a local UTF-8 file
  (optional BOM, at most 65,536 bytes). One directive per line; blank lines and
  lines starting with `#` after trimming are ignored. Supported directives:
  `note <text>`, `request-quality-check`, `conclude observed` (or `auto`,
  `clean`, `issues-found`, `incomplete`, optionally followed by text),
  `error [detail]`. An optional `path=<root>` on the check is compared as text
  only. Only the original CLI target can be audited. Other actions are rejected.
- `--max-steps` defaults to 8 (1–64); `--cancel-after` (1–64) requests a stop
  after that many decisions if the session is still running. Cancellation wins
  over budget at a step boundary; neither interrupts an active core scan.
- Session JSON is separate from the unchanged `review` schema. `simulation`
  records `simulated`, `model`, `model_source`, `script_entries` and a note.
  `events` are ordered by `seq` and include step, kind, from/to and detail.
  `steps` counts returned decisions, including rejected ones, not provider errors.
  `max_steps`, `end_reason`, `exit_code` and `complete` describe the session.
  `audit` is the actual `review` report (null before execution), retained even
  on a later stop. `conclusion` is null unless the claim is validated. The
  accepted summary is derived from core facts; provider text in events is
  untrusted and may be wrong. Do not put secrets in scripts.
- `complete` requires a validated conclusion **and** `audit.complete=true`.
  Findings plus unchecked sources still give exit 1, `complete=false`, with
  details in `audit.skipped` / `audit.errors`. An empty source set cannot
  support an agent `clean` claim (exit 7); the embedded review is unchanged.

## Exit codes

`review` and normally concluded agent runs use the following codes:

| Code | Meaning |
| --- | --- |
| `0` | `clean`: every discovered source file was checked and no rule reported anything. |
| `1` | `issues-found`: at least one finding was reported (findings win over `incomplete`). |
| `2` | Usage error or invalid target path. **No report** is written (stdout empty). |
| `3` | `incomplete`: no findings, but at least one in-scope source file could not be checked. |

Precedence: `2` (fatal) > `1` (findings) > `3` (incomplete) > `0` (clean).

A tree is **never** reported as `clean` while an in-scope source file went
unchecked: skipped files with reason `too-large`, `invalid-utf8` or `unreadable`,
and any structural `errors` entry, flip `complete` to `false` and the outcome to
`incomplete` (exit 3) unless there are findings (exit 1). Skips that are pure policy (`link`, `not-regular-file`) are
listed in `skipped` but do not make the scan incomplete.

For `agent demo`, invalid provider/script input also returns 2 with no report.
A session that stops without concluding returns its own status even if it
already has audit evidence:

| Code | `end_reason` |
| --- | --- |
| `4` | `step-budget-exhausted` |
| `5` | `model-error` (script exhausted or simulated provider error) |
| `6` | `cancelled` |
| `7` | `action-rejected`, `illegal-transition` or `conclusion-rejected` |

## Report format

The following schema is for `review` and the nested agent `audit` object.

`--format json` prints a stable, pretty printed document with a fixed key order
(2-space indent, `\n` line endings, UTF-8, no timestamps, no durations, no host
names). Two runs over an unchanged tree produce byte-identical output.

```json
{
  "schema_version": 1,
  "tool": { "name": "aries-audit", "version": "0.1.0" },
  "target": { "root": "D:/ai-project/rust/fixtures/issues", "relative_path_style": "forward-slash" },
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
    }
  ],
  "skipped": [],
  "errors": [],
  "ignored_directories": [".git", "node_modules", "target"]
}
```

(Only the first of the three findings of `fixtures/issues` is shown above; the
real output lists all three, sorted by file. The exact full document is pinned
by the golden test `json_report_matches_the_golden_document`.)

Field notes:

- `target.root`: canonical target directory, forward slashes, no `\\?\` prefix.
- `findings[].file`, `skipped[].path`, `errors[].path`: **relative** to
  `target.root`, always `/` separated. Top-level entries have no prefix.
- `findings[].line` is 1-based; `column` is a 1-based character column, or `null`
  when the rule has no single position.
- `stats.files_discovered` = source files found (`.rs`, `.ts`, `.java`),
  `files_checked` + unchecked files = `files_discovered`,
  `files_not_source` = files with other extensions,
  `files_skipped` = number of entries in `skipped` (policy skips included).
- `skipped[].reason` ∈ `link`, `not-regular-file`, `too-large`, `invalid-utf8`,
  `unreadable`.
- `errors[].kind` ∈ `directory-unreadable`, `directory-entry-unreadable`,
  `metadata-unreadable`, `depth-limit`.
- `findings` is sorted by `(file, line, column, rule_id, message)`.
- `rules` / `ignored_directories` are constant for a given tool version.

`--format text` prints the same information for humans:

```text
aries-audit 0.1.0 (report schema 1)
target: D:/ai-project/rust/fixtures/issues
rules: QA001 (low): line ends with trailing whitespace | QA002 (low): file does not end with a newline
ignored directories: .git, node_modules, target

findings (3):
  java/Bad.java:6  QA002 low  file does not end with a newline
  src/lib.rs:3:10  QA001 low  line ends with 3 trailing whitespace character(s)
  web/index.ts:3:24  QA001 low  line ends with 1 trailing whitespace character(s)

summary: discovered=3 checked=3 skipped=0 not_source=0 findings=3 errors=0 rules=2
outcome: issues-found (complete=true)
```

## Rules

| ID | Severity | Summary | Detection |
| --- | --- | --- | --- |
| `QA001` | low | line ends with trailing whitespace | A line ends with one or more `' '` or `'\t'` characters. `column` points at the first trailing character. |
| `QA002` | low | file does not end with a newline | A non-empty file whose last byte is not `\n`. `line` is the last line, `column` is `null`. |

Both rules are pure functions of the decoded text (`\n` and `\r\n` line endings
are both handled; the terminator is never part of the inspected line). Neither
rule reports anything security related, and no rule executes, compiles or
interprets the audited code.

## Scope and limits

- **Extensions**: only `.rs`, `.ts`, `.java` (case-insensitive) are audited.
  Other files are counted in `stats.files_not_source`.
- **Never traversed**: `.git`, `node_modules`, `target` (case-insensitive, any
  depth). They are listed in `ignored_directories`.
- **Links**: symbolic links and Windows directory junctions are never followed —
  the entry is listed in `skipped` with reason `link`. The walk therefore
  cannot escape the audited root.
- **Depth**: capped at 64 directory levels; deeper subtrees are reported as a
  `depth-limit` error and make the scan incomplete.
- **File size**: files larger than `--max-file-size` (default 1 MiB) are skipped
  with reason `too-large` and make the scan incomplete.
- **Encoding**: files must be valid UTF-8. Invalid files are skipped with reason
  `invalid-utf8` and make the scan incomplete. There is no lossy decoding.
- **Read-only**: in non-test code the tool only calls `read_dir`,
  `symlink_metadata`, `metadata` and `File::open`. It never creates, writes,
  renames or deletes anything. (`fs::write`/`fs::remove_file` appear only inside
  `#[cfg(test)]` unit tests that build their own temp files.)
- **Offline / no execution**: no network (`std::net` is never imported), no
  subprocess (`std::process::Command` is never used; only `ExitCode` is
  imported), no real model, no API key, no environment variable is read, and the
  binary has no third party dependencies.
- **Not a proof of correctness**: a `clean` result only means the two rules
  above found nothing in the files that were actually checked.

## Reproducible acceptance run

Fixtures live in `fixtures/` (self-made, no external project is read):

| Fixture | Purpose |
| --- | --- |
| `fixtures/clean` | `.rs`, `.ts`, `.java` samples with no findings → exit 0. |
| `fixtures/issues` | 3 findings: `src/lib.rs:3:10` (3 trailing spaces), `web/index.ts:3:24` (trailing tab), `java/Bad.java:6` (no final newline) → exit 1. |
| `fixtures/ignored-dirs` | Broken sources under `node_modules/` and `target/` plus one clean `src/main.rs` → exit 0, `files_discovered = 1`. |

Run everything from the repository root:

```powershell
. .\scripts\dev-env.ps1
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release --locked
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify-stage02.ps1
```

`scripts/verify.ps1` runs 22 black-box cases against
`target\release\aries-audit.exe` — help/version, issues/clean/ignored fixtures,
invalid paths and options, byte-stable JSON, incomplete scan (exit 3),
`--max-file-size`, a Chinese-name directory with spaces, `.git` +
`node_modules` + `target` + a real NTFS junction created with `mklink /J`, and a
read-only file whose content and directory listing are compared before and
after the run. It creates its fixtures only inside `%TEMP%` and prints
`cases=N failures=M`; exit code 0 means every case passed.

`scripts/verify-stage02.ps1` parses session JSON, checks the event sequence,
compares embedded audit evidence with real `review` output, and checks both
mock providers and failure exits. It uses repository fixtures plus a temporary
subdirectory under `target/` which is removed afterwards.

## Project layout

```text
D:\ai-project\rust
├─ Cargo.toml                      workspace (edition 2024, resolver 3, no external deps)
├─ Cargo.lock                      lockfile (three local crates only)
├─ README.md
├─ .gitignore
├─ crates/
│  ├─ aries-audit-core/           library: input, walker, rules, model, report, audit
│  │  ├─ src/lib.rs                re-exports, VERSION
│  │  ├─ src/error.rs              AuditError (fatal errors)
│  │  ├─ src/input.rs              resolve_target, normalize_path
│  │  ├─ src/walker.rs             deterministic enumeration, ignore policy
│  │  ├─ src/rules/mod.rs          Rule trait, registry, evaluate, text_lines
│  │  ├─ src/rules/trailing_whitespace.rs   QA001
│  │  ├─ src/rules/missing_final_newline.rs QA002
│  │  ├─ src/model.rs              report model, Outcome/exit_code, sorting
│  │  ├─ src/report.rs             render_json, render_text
│  │  ├─ src/audit.rs              run_audit orchestration, size/UTF-8 limits
│  │  └─ tests/audit_fixtures.rs   library integration tests
│  ├─ aries-audit-runtime/         library: decision protocol, mocks, policy, state, session, rendering
│  └─ aries-audit-cli/            binary `aries-audit`
│     ├─ src/main.rs               entry point, exit code mapping
│     ├─ src/args.rs               argument parsing, help text
│     ├─ src/agent.rs              mock selection, script input and agent session
│     └─ tests/cli.rs              end-to-end tests, golden JSON
├─ fixtures/                       clean / issues / ignored-dirs samples
├─ scripts/
│  ├─ dev-env.ps1                  session-only toolchain activation
│  ├─ verify.ps1                   review acceptance run
│  └─ verify-stage02.ps1           agent acceptance run
└─ docs/stages/{01,02}.md          stage records
```

## Out of scope

- No real LLM audit, vendor adapter, routing service or generic external tools.
- No TypeScript/Node client, no JSON schema file, no plugin API for rules.
- No auto-fix, no `--fix`, no baseline/suppression file, no SARIF output.
- Only two low-severity whitespace rules; no language-aware analysis.
- Rules cannot be selected or configured individually yet.
- Reading of a single exact file (only directories are accepted as target).
