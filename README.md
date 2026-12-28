# Aries Audit

Deterministic read-only QA for local source trees. Offline by default.
Rust core, controlled agent runtime, optional HTTP model adapters and CLI.

> **Scope:** [Stage 1](docs/stages/01.md) records the original `review`
> verification under the previous name. [Stage 2](docs/stages/02.md) adds
> `agent demo` with two local **mock** providers and real read-only checks.
> [Stage 3](docs/stages/03.md) adds explicit HTTP decisions. No model service
> or API key is needed for `review`, `agent demo` or offline tests. Real HTTP
> against synthetic loopback servers is **not** live model verification.
> **Stage 3 passed**: on 2026-12-28 the user verified two decisions with
> official DeepSeek on one temporary synthetic clean sample. This was not a
> semantic audit of production code. Official OpenAI remains unverified and
> was not required for this stage.

## Contents

- [Requirements](#requirements)
- [Build, format, lint, test](#build-format-lint-test)
- [Commands](#commands)
- [Offline agent demo](#offline-agent-demo)
- [Opt-in model decisions](#opt-in-model-decisions)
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
- Core and runtime have no external dependencies. The workspace now uses
  crates.io packages pinned by `Cargo.lock` for the HTTP adapters and CLI.
  The first build needs the relevant packages cached or access to crates.io.
  Use `--locked --offline` for subsequent cache-only builds.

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
aries-audit agent model <path> --config <file> --allow-network [--max-steps <1|2>]
                       [--cancel-after <1|2>] [--format <text|json>] [--max-file-size <bytes>]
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

## Opt-in model decisions

**May incur fees.** Only `agent model` with both `--allow-network` and a
trusted `--config` can make model requests. No discovery, implicit settings,
retry, redirect, proxy, fallback to mocks or fallback to another provider.
No keys in arguments, JSON, source files or logs. Keep your configuration
outside the repository. Do not use a configuration supplied by an audited tree.

Example for a **separately authorized, already running** local Chat Completions
server. Replace the model and port with the actual ones. Do not probe ports.
Save this as `$HOME\aries-chat.json` (UTF-8, optional BOM, regular file, at
most 16 KiB):

```json
{
  "provider": "openai-chat",
  "model": "my-local-model",
  "endpoint": "http://127.0.0.1:8080/v1/chat/completions",
  "timeout_ms": 30000,
  "max_output_tokens": 256
}
```

```powershell
# Sends real HTTP only when deliberately run. This is NOT a verification step.
.\target\release\aries-audit.exe agent model .\fixtures\clean --config "$HOME\aries-chat.json" --allow-network --format json
```

- Required: `provider`, `model` (public identifier, 1-128 ASCII characters,
  starts with a letter/digit, then letters, digits or `_./:-`, no `..` or
  `sk-` prefix), `endpoint` (full canonical URL, not a base URL). No URL
  credentials, query, fragment, encoded paths, implicit normalization or
  insecure TLS. HTTP only on literal `127.0.0.1` or `[::1]`.
- `openai-responses` accepts **only** `https://api.openai.com/v1/responses`
  with `"key_env":"ARIES_OPENAI_API_KEY"`. Requires streaming Responses and
  strict JSON Schema support. `store:false` is requested, not a guarantee of
  server-side data handling. `loopback-responses` is a separate test adapter
  restricted to numeric loopback and `/v1/responses`. It cannot use that key.
- `openai-chat` requires a URL ending in `/chat/completions` and streaming
  `choices[0].delta.content`, `finish_reason: stop`, `[DONE]`. Requests use
  `stream_options.include_usage` and `max_tokens`. Check server compatibility.
- Omit `key_env` only for anonymous loopback. For authenticated Chat or
  loopback fixtures use `"key_env":"ARIES_AUDIT_COMPAT_KEY"` and independently
  set `ARIES_AUDIT_COMPAT_ENDPOINT` in the process to the **exact** URL. Use a
  separate credential for that destination. Never reuse the official OpenAI
  key or a key for a different destination. Do not send secrets over HTTP.
- Optional `timeout_ms` 1-120000 (default 30000, per request including the
  stream), `max_output_tokens` 16-4096 (default 256, per request). Unknown,
  duplicate or invalid fields fail closed. Default and hard maximum: **two**
  requests. `--max-steps 1` stops before a second request. A token parameter
  is not a spending guarantee; input tokens may also be billed. Ctrl+C cancels
  pending I/O; `--cancel-after` acts between steps. Neither can undo billing
  or interrupt an already running synchronous QA scan.

Only the phase and, after QA, `complete`, `findings`, `files_checked`,
`files_skipped`, `errors` leave the runtime as audit data. No source, names,
paths, host details, script data, provider prose or prior messages. This is
not a source-code review by an LLM. The client sends fixed instructions,
protocol fields, the configured model ID and, if selected, the bound Bearer
header. As with any network call, the service can see connection metadata.
Local reports **do** contain paths. Keep them private.

Progress on stderr contains only step and accumulated decision bytes. The final
local session report on stdout uses `command: agent model`; `simulation.model`
identifies the adapter, not the vendor model ID. `simulated: false` means
HTTP mode, not proof of inference. `requests` counts attempts. `usage`
contains input, output and total tokens summed independently; unavailable or
incomplete counts are JSON `null` / text `unknown`, not zero.

### Separate live smoke (not part of offline acceptance)

#### Stage 3: official DeepSeek (passed)

The [user-reported live result](docs/stages/03.md#7-真机验收结论) is separate
from the offline tests. Repeating the live check is not required.

Use an interactive **Windows PowerShell 5.1** console, a trusted checkout and
local temp directory. Build before entering any key (cached dependencies):

```powershell
Set-Location 'D:\ai-project\rust'
. .\scripts\dev-env.ps1
cargo build --workspace --release --locked --offline
if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
```

**Only after approving live calls and fees**, run separately. Enter a **new**
DeepSeek key only at the masked prompt. No pre-set keys, redirected input,
extra switches, custom URLs or model overrides. Do not send a key to chat.

```powershell
powershell.exe -NoProfile -File .\scripts\smoke-stage03-deepseek.ps1 -AllowDeepSeek
$LASTEXITCODE
```

- One release EXE invocation, at most **two** POSTs to
  `https://api.deepseek.com/chat/completions`, `deepseek-flash`, **512**
  output tokens and 30 seconds per request, zero retries. Inputs can also
  cost money. Only this exact `openai-chat` endpoint/model pair adds
  `thinking:{"type":"disabled"}` and `response_format:{"type":"json_object"}`
  to the JSON-instructed request. See [DeepSeek Chat Completions](https://api-docs.deepseek.com/zh-cn/api/create-chat-completion).
- The script builds no code. It passes only `SystemRoot`, the exact compatible
  endpoint binding and the new key to the EXE via a fresh child environment.
  No key in arguments, files or parent settings. The child needs plaintext
  in memory; use a trusted machine. The temporary config and single synthetic
  clean source are removed afterwards. No repository scan.
- Exit 0 requires two requests, the actual check of one file, verified `clean`
  conclusion and complete token totals. Share only the script's summary line
  with `usage`, not raw reports. On failure, stop; do not automatically retry.

#### Optional official OpenAI (separate, unverified)

Not required for Stage 3. After approving the model ID, costs and destination, build the release EXE.
Use an isolated PowerShell session and your local secret manager to inject
`ARIES_OPENAI_API_KEY` for that process only. Alternatively, in Windows
PowerShell, enter the key via the masked prompt below, **not** as a literal
command. Do not paste credentials into chats or use a persisted setting.

```powershell
# Run ONLY after explicit approval. Review the token ceiling before running.
$model = Read-Host 'Approved OpenAI model ID'
$secret = Read-Host 'Aries OpenAI key' -AsSecureString
try {
    $env:ARIES_OPENAI_API_KEY = [System.Net.NetworkCredential]::new('', $secret).Password
    powershell -NoProfile -File .\scripts\smoke-stage03.ps1 -AllowOpenAI -Model $model -MaxOutputTokens 256
    $LASTEXITCODE
} finally {
    Remove-Item Env:ARIES_OPENAI_API_KEY -ErrorAction SilentlyContinue
    $secret.Dispose()
}
```

The script creates one clean synthetic source and a key-free temporary config,
uses the pinned official provider, runs the EXE once (at most two POSTs, no
retry), checks the actual audit and validated `clean` conclusion, then removes
the temporary files. It does not scan this repository. Exit 0 requires a full
round trip. A rejection, timeout or incomplete stream is **not** a pass.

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

Invalid agent options, provider/script/config or missing required credentials also return 2 with no report.
A session that stops without concluding returns its own status even if it
already has audit evidence:

| Code | `end_reason` |
| --- | --- |
| `4` | `step-budget-exhausted` |
| `5` | `model-error` (mock failure, HTTP/stream error or invalid model decision) |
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
- **Read-only**: for the audited tree the core uses `read_dir`,
  `symlink_metadata`, `metadata` and `File::open`. It never creates, writes,
  renames or deletes anything. (`fs::write`/`fs::remove_file` appear only inside
  `#[cfg(test)]` unit tests that build their own temp files.)
- **Offline by default / no execution**: `review` and `agent demo` do not
  load model configuration or use network providers. Only the separate opt-in
  command can contact the selected endpoint. No shell, subprocess tool,
  model-supplied path or external audit tool is exposed to a model.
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
powershell -NoProfile -File .\scripts\verify.ps1
powershell -NoProfile -File .\scripts\verify-stage02.ps1
powershell -NoProfile -File .\scripts\verify-stage03.ps1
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

`scripts/verify-stage03.ps1` checks both unauthorised smoke guards and runs
locked offline release tests for the adapter and the actual CLI EXE against
isolated temporary loopback servers. No model, account or live API required.

## Project layout

```text
D:\ai-project\rust
├─ Cargo.toml                      workspace (edition 2024, resolver 3)
├─ Cargo.lock                      local crates and pinned crates.io packages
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
│  ├─ aries-audit-model/           config, wire mapping, HTTP, bounded SSE, strict decisions
│  └─ aries-audit-cli/            binary `aries-audit`
│     ├─ src/main.rs               entry point, exit code mapping
│     ├─ src/args.rs               argument parsing, help text
│     ├─ src/agent.rs              provider selection, cancellation and agent session
│     └─ tests/cli.rs              offline tests; tests/model_cli.rs: HTTP round trips
├─ fixtures/                       clean / issues / ignored-dirs samples
├─ scripts/
│  ├─ dev-env.ps1                  session-only toolchain activation
│  ├─ verify.ps1                   review acceptance run
│  ├─ verify-stage02.ps1           mock acceptance run
│  ├─ verify-stage03.ps1           offline release HTTP acceptance
│  ├─ smoke-stage03-deepseek.ps1   opt-in Stage 3 live check (DeepSeek)
│  └─ smoke-stage03.ps1            separate optional OpenAI check
└─ docs/stages/{01,02,03}.md          stage records
```

## Out of scope

- No source submission to LLMs, routing service or generic external tools.
- No TypeScript/Node client, no JSON schema file, no plugin API for rules.
- No auto-fix, no `--fix`, no baseline/suppression file, no SARIF output.
- Only two low-severity whitespace rules; no language-aware analysis.
- Rules cannot be selected or configured individually yet.
- Reading of a single exact file (only directories are accepted as target).
