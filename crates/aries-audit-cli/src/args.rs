//! Hand written argument parsing (no third party dependencies).

use std::path::PathBuf;

use aries_audit_core::{DEFAULT_MAX_FILE_SIZE, VERSION};
use aries_audit_runtime::{DEFAULT_MAX_STEPS, MAX_ALLOWED_STEPS};

/// Output format of a `review` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
}

/// A parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Review(ReviewArgs),
    Agent(AgentArgs),
}

/// Arguments of `aries-audit review`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewArgs {
    pub target: PathBuf,
    pub format: Format,
    pub max_file_size: u64,
}

/// Network configuration is only available via the separate opt-in command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provider {
    Scripted,
    Observing,
    Http(PathBuf),
}

/// Arguments shared by the two agent commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentArgs {
    pub target: PathBuf,
    pub format: Format,
    pub provider: Provider,
    /// Optional script for the scripted provider only.
    pub script: Option<PathBuf>,
    /// Step budget of the loop.
    pub max_steps: u32,
    /// Cancel the loop after this many steps (deterministic demo of
    /// cancellation).
    pub cancel_after: Option<u32>,
    pub max_file_size: u64,
}

/// A command line error: always maps to exit code 2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageError {
    pub message: String,
    pub hint: &'static str,
}

impl UsageError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            hint: "run `aries-audit --help` for usage",
        }
    }
}

/// Help text printed for `--help` / `help`.
pub fn help_text() -> String {
    format!(
        "\
aries-audit {VERSION}
Deterministic read-only code quality audit. Offline unless agent model is explicitly enabled.

USAGE:
    aries-audit --help
    aries-audit --version
    aries-audit review <path> [--format <text|json>] [--max-file-size <bytes>]
    aries-audit agent demo <path> [--format <text|json>] [--provider <id>]
                               [--script <file>]
                               [--max-steps <n>] [--cancel-after <n>]
                               [--max-file-size <bytes>]
    aries-audit agent model <path> --config <file> --allow-network [--format <text|json>]
                               [--max-steps <1|2>] [--cancel-after <n>]
                               [--max-file-size <bytes>]

COMMANDS:
    review <path>          Audit a local directory in place (never writes to it).
    agent demo <path>      Run the controlled agent loop with the SIMULATED
                           offline mock provider, execute the real read-only
                           quality check at most once, consume the report and
                           stop. Does not contact a language model.
    agent model <path>     Opt in to HTTP decisions (may incur costs). Requires
                           --allow-network and a strict JSON --config file.
                           No keys on the command line. At most two requests;
                           Ctrl+C cancels. See README for endpoint policy.

OPTIONS:
    -h, --help             Show this help and exit 0.
    -V, --version          Show the version and exit 0.
    --format <text|json>   Output format. Default: text.
    --max-file-size <n>    Skip source files larger than <n> bytes.
                           Default: {DEFAULT_MAX_FILE_SIZE}.

AGENT DEMO OPTIONS:
    --provider <id>        scripted-mock (default) or observing-mock (2 steps).
    --script <file>        scripted-mock only: UTF-8, up to 65536 bytes.
                           Default: the built-in 3 decision script
                           (note, request-quality-check, conclude observed).
    --max-steps <n>        Step budget of the agent loop, 1..={MAX_ALLOWED_STEPS}.
                           Default: {DEFAULT_MAX_STEPS}.
    --cancel-after <n>     Cancel the loop after <n> steps (cancellation demo).

RULES:
    QA001  low   line ends with trailing whitespace
    QA002  low   file does not end with a newline

SCOPE:
    Source extensions: .rs, .ts, .java
    Never traversed:   .git, node_modules, target
    Symlinks and Windows directory junctions are never followed.

EXIT CODES:
    0   clean: every discovered source file was checked, no findings
    1   findings reported
    2   usage error or invalid target path (no report written)
    3   incomplete: no findings, but some in-scope file could not be checked

AGENT EXIT CODES:
    0   concluded clean with at least one checked file
    1   concluded and the deterministic audit reported findings
    2   usage error or invalid target path (no report written)
    3   concluded incomplete without findings
    4   agent loop stopped by the step budget
    5   decision model failed (mock failure or HTTP adapter error)
    6   agent loop cancelled
    7   decision rejected: unauthorized action, path redirect, illegal state
        transition or a conclusion the executed check does not support

EXAMPLES:
    aries-audit review .\\fixtures\\issues --format json
    aries-audit agent demo .\\fixtures\\issues --format json
    aries-audit agent demo .\\fixtures\\clean --format json --max-steps 8
    aries-audit agent demo .\\fixtures\\issues --provider observing-mock
    aries-audit review C:\\work\\repo --format text
    aries-audit review C:\\work\\repo --format json --max-file-size 262144
"
    )
}

/// Parse arguments (without the program name).
pub fn parse_args<I>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = String>,
{
    let args: Vec<String> = args.into_iter().collect();
    let Some(first) = args.first() else {
        return Err(UsageError::new("missing command"));
    };

    match first.as_str() {
        "--help" | "-h" | "help" => {
            if args.len() > 1 {
                return Err(UsageError::new(format!(
                    "unexpected argument after {first}: {}",
                    args[1]
                )));
            }
            Ok(Command::Help)
        }
        "--version" | "-V" | "version" => {
            if args.len() > 1 {
                return Err(UsageError::new(format!(
                    "unexpected argument after {first}: {}",
                    args[1]
                )));
            }
            Ok(Command::Version)
        }
        "review" => {
            // `review --help` shows global help; `review -- --help` keeps the
            // literal value as a path.
            for arg in &args[1..] {
                if arg == "--" {
                    break;
                }
                if arg == "--help" || arg == "-h" {
                    return Ok(Command::Help);
                }
            }
            parse_review(&args[1..]).map(Command::Review)
        }
        "agent" => {
            for arg in &args[1..] {
                if arg == "--" {
                    break;
                }
                if arg == "--help" || arg == "-h" {
                    return Ok(Command::Help);
                }
            }
            if args.get(1).is_some_and(|arg| arg == "model") {
                // No raw argument (including an accidental credential) in diagnostics.
                return parse_model(&args[2..]).map(Command::Agent).ok_or_else(|| UsageError::new(
                    "agent model requires a target, --config <file>, --allow-network and valid, non-duplicate options"
                ));
            }
            parse_agent(&args[1..]).map(Command::Agent)
        }
        other => Err(UsageError::new(format!("unknown command: {other}"))),
    }
}

fn parse_review(args: &[String]) -> Result<ReviewArgs, UsageError> {
    let mut target: Option<PathBuf> = None;
    let mut format = Format::Text;
    let mut max_file_size = DEFAULT_MAX_FILE_SIZE;
    let mut positional_only = false;

    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        index += 1;

        if positional_only {
            set_target(&mut target, arg)?;
            continue;
        }

        if arg == "--" {
            positional_only = true;
            continue;
        }

        if let Some(value) = arg.strip_prefix("--format=") {
            format = parse_format(value)?;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--max-file-size=") {
            max_file_size = parse_max_file_size(value)?;
            continue;
        }

        match arg.as_str() {
            "--format" => {
                let value = next_value(args, &mut index, "--format")?;
                format = parse_format(&value)?;
            }
            "--max-file-size" => {
                let value = next_value(args, &mut index, "--max-file-size")?;
                max_file_size = parse_max_file_size(&value)?;
            }
            other if other.starts_with('-') && other.len() > 1 => {
                return Err(UsageError::new(format!("unknown option: {other}")));
            }
            other => set_target(&mut target, other)?,
        }
    }

    let Some(target) = target else {
        return Err(UsageError::new("`review` requires a target directory"));
    };
    Ok(ReviewArgs {
        target,
        format,
        max_file_size,
    })
}

fn parse_model(args: &[String]) -> Option<AgentArgs> {
    use aries_audit_model::MAX_REQUESTS;
    let mut target = None;
    let mut config = None;
    let mut allow = false;
    let mut max_steps = None;
    let mut cancel_after = None;
    let mut max_file_size = None;
    let mut format = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            set_target(&mut target, args.next()?).ok()?;
            if args.next().is_some() {
                return None;
            }
            break;
        }
        if !arg.starts_with('-') {
            set_target(&mut target, arg).ok()?;
            continue;
        }
        if arg == "--allow-network" && !allow {
            allow = true;
            continue;
        }
        let (key, value) = match arg.split_once('=') {
            Some(pair) => pair,
            None => (arg.as_str(), args.next()?.as_str()),
        };
        match key {
            "--format" if format.is_none() => format = Some(parse_format(value).ok()?),
            "--config"
                if config.is_none() && !value.trim().is_empty() && !value.starts_with('-') =>
            {
                config = Some(PathBuf::from(value))
            }
            "--max-steps" if max_steps.is_none() => max_steps = Some(parse_max_steps(value).ok()?),
            "--cancel-after" if cancel_after.is_none() => {
                cancel_after = Some(parse_cancel_after(value).ok()?)
            }
            "--max-file-size" if max_file_size.is_none() => {
                max_file_size = Some(parse_max_file_size(value).ok()?)
            }
            _ => return None,
        }
    }
    let max_steps = max_steps.unwrap_or(MAX_REQUESTS);
    if !allow || max_steps > MAX_REQUESTS || cancel_after.is_some_and(|n| n > MAX_REQUESTS) {
        return None;
    }
    Some(AgentArgs {
        target: target?,
        provider: Provider::Http(config?),
        script: None,
        max_steps,
        cancel_after,
        format: format.unwrap_or(Format::Text),
        max_file_size: max_file_size.unwrap_or(DEFAULT_MAX_FILE_SIZE),
    })
}

fn parse_agent(args: &[String]) -> Result<AgentArgs, UsageError> {
    let mut subcommand: Option<String> = None;
    let mut target: Option<PathBuf> = None;
    let mut format = Format::Text;
    let mut script: Option<PathBuf> = None;
    let mut provider = None;
    let mut max_steps = DEFAULT_MAX_STEPS;
    let mut cancel_after: Option<u32> = None;
    let mut max_file_size = DEFAULT_MAX_FILE_SIZE;
    let mut positional_only = false;

    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        index += 1;

        if positional_only {
            if subcommand.is_none() {
                return Err(UsageError::new(format!(
                    "unknown agent subcommand: {arg} (expected `demo` or `model`)"
                )));
            }
            set_target(&mut target, arg)?;
            continue;
        }

        if arg == "--" {
            positional_only = true;
            continue;
        }

        if let Some(value) = arg.strip_prefix("--format=") {
            format = parse_format(value)?;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--max-file-size=") {
            max_file_size = parse_max_file_size(value)?;
            continue;
        }
        if arg == "--provider" || arg.starts_with("--provider=") {
            if provider.is_some() {
                return Err(UsageError::new("--provider may only be specified once"));
            }
            let value = match arg.strip_prefix("--provider=") {
                Some(value) => value.to_string(),
                None => next_value(args, &mut index, "--provider")?,
            };
            provider = Some(match value.as_str() {
                "scripted-mock" => Provider::Scripted,
                "observing-mock" => Provider::Observing,
                _ => {
                    return Err(UsageError::new(format!(
                        "unknown provider: {value} (expected scripted-mock or observing-mock)"
                    )));
                }
            });
            continue;
        }
        if let Some(value) = arg.strip_prefix("--script=") {
            script = Some(parse_script_path(value)?);
            continue;
        }
        if let Some(value) = arg.strip_prefix("--max-steps=") {
            max_steps = parse_max_steps(value)?;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--cancel-after=") {
            cancel_after = Some(parse_cancel_after(value)?);
            continue;
        }

        match arg.as_str() {
            "--format" => {
                let value = next_value(args, &mut index, "--format")?;
                format = parse_format(&value)?;
            }
            "--max-file-size" => {
                let value = next_value(args, &mut index, "--max-file-size")?;
                max_file_size = parse_max_file_size(&value)?;
            }
            "--script" => {
                let value = next_value(args, &mut index, "--script")?;
                script = Some(parse_script_path(&value)?);
            }
            "--max-steps" => {
                let value = next_value(args, &mut index, "--max-steps")?;
                max_steps = parse_max_steps(&value)?;
            }
            "--cancel-after" => {
                let value = next_value(args, &mut index, "--cancel-after")?;
                cancel_after = Some(parse_cancel_after(&value)?);
            }
            other if other.starts_with('-') && other.len() > 1 => {
                return Err(UsageError::new(format!("unknown option: {other}")));
            }
            other => {
                if subcommand.is_none() {
                    if other != "demo" {
                        return Err(UsageError::new(format!(
                            "unknown agent subcommand: {other} (expected `demo` or `model`)"
                        )));
                    }
                    subcommand = Some(other.to_string());
                } else {
                    set_target(&mut target, other)?;
                }
            }
        }
    }

    if subcommand.is_none() {
        return Err(UsageError::new(
            "`agent` requires a subcommand: `agent demo <path>`",
        ));
    }
    let Some(target) = target else {
        return Err(UsageError::new("`agent demo` requires a target directory"));
    };
    let provider = provider.unwrap_or(Provider::Scripted);
    if provider == Provider::Observing && script.is_some() {
        return Err(UsageError::new(
            "--script requires --provider scripted-mock",
        ));
    }
    Ok(AgentArgs {
        provider,
        target,
        format,
        script,
        max_steps,
        cancel_after,
        max_file_size,
    })
}

fn parse_script_path(value: &str) -> Result<PathBuf, UsageError> {
    if value.trim().is_empty() {
        return Err(UsageError::new("--script requires a file path"));
    }
    Ok(PathBuf::from(value))
}

fn parse_max_steps(value: &str) -> Result<u32, UsageError> {
    match value.parse::<u32>() {
        Ok(0) => Err(UsageError::new("--max-steps must be greater than 0")),
        Ok(steps) if steps > MAX_ALLOWED_STEPS => Err(UsageError::new(format!(
            "--max-steps must not exceed {MAX_ALLOWED_STEPS}"
        ))),
        Ok(steps) => Ok(steps),
        Err(_) => Err(UsageError::new(format!(
            "invalid --max-steps value: {value}"
        ))),
    }
}

fn parse_cancel_after(value: &str) -> Result<u32, UsageError> {
    match value.parse::<u32>() {
        Ok(0) => Err(UsageError::new("--cancel-after must be greater than 0")),
        Ok(steps) if steps > MAX_ALLOWED_STEPS => Err(UsageError::new(format!(
            "--cancel-after must not exceed {MAX_ALLOWED_STEPS}"
        ))),
        Ok(steps) => Ok(steps),
        Err(_) => Err(UsageError::new(format!(
            "invalid --cancel-after value: {value}"
        ))),
    }
}

fn next_value(args: &[String], index: &mut usize, option: &str) -> Result<String, UsageError> {
    let Some(value) = args.get(*index) else {
        return Err(UsageError::new(format!("{option} requires a value")));
    };
    *index += 1;
    Ok(value.clone())
}

fn set_target(target: &mut Option<PathBuf>, value: &str) -> Result<(), UsageError> {
    if target.is_some() {
        return Err(UsageError::new(format!(
            "unexpected extra argument: {value}"
        )));
    }
    *target = Some(PathBuf::from(value));
    Ok(())
}

fn parse_format(value: &str) -> Result<Format, UsageError> {
    match value {
        "text" => Ok(Format::Text),
        "json" => Ok(Format::Json),
        other => Err(UsageError::new(format!(
            "unsupported format: {other} (expected `text` or `json`)"
        ))),
    }
}

fn parse_max_file_size(value: &str) -> Result<u64, UsageError> {
    match value.parse::<u64>() {
        Ok(0) => Err(UsageError::new("--max-file-size must be greater than 0")),
        Ok(size) => Ok(size),
        Err(_) => Err(UsageError::new(format!(
            "invalid --max-file-size value: {value}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, UsageError> {
        parse_args(args.iter().map(|arg| (*arg).to_string()))
    }

    #[test]
    fn help_and_version_are_recognised() {
        assert_eq!(parse(&["--help"]), Ok(Command::Help));
        assert_eq!(parse(&["-h"]), Ok(Command::Help));
        assert_eq!(parse(&["--version"]), Ok(Command::Version));
        assert_eq!(parse(&["-V"]), Ok(Command::Version));
        assert_eq!(parse(&["review", "--help"]), Ok(Command::Help));
    }

    #[test]
    fn review_defaults_to_text_format() {
        let command = parse(&["review", "some/dir"]).expect("valid");
        let Command::Review(args) = command else {
            panic!("expected review");
        };
        assert_eq!(args.target, PathBuf::from("some/dir"));
        assert_eq!(args.format, Format::Text);
        assert_eq!(args.max_file_size, DEFAULT_MAX_FILE_SIZE);
    }

    #[test]
    fn review_accepts_options_in_any_order() {
        let command = parse(&[
            "review",
            "--format",
            "json",
            "some/dir",
            "--max-file-size=1024",
        ])
        .expect("valid");
        let Command::Review(args) = command else {
            panic!("expected review");
        };
        assert_eq!(args.format, Format::Json);
        assert_eq!(args.max_file_size, 1024);
        assert_eq!(args.target, PathBuf::from("some/dir"));
    }

    #[test]
    fn positionals_after_double_dash_are_not_options() {
        let command = parse(&["review", "--", "--weird-dir-name"]).expect("valid");
        let Command::Review(args) = command else {
            panic!("expected review");
        };
        assert_eq!(args.target, PathBuf::from("--weird-dir-name"));
    }

    #[test]
    fn invalid_command_lines_are_rejected() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["audit", "dir"]).is_err());
        assert!(parse(&["review"]).is_err());
        assert!(parse(&["review", "a", "b"]).is_err());
        assert!(parse(&["review", "dir", "--format", "xml"]).is_err());
        assert!(parse(&["review", "dir", "--format"]).is_err());
        assert!(parse(&["review", "dir", "--max-file-size", "0"]).is_err());
        assert!(parse(&["review", "dir", "--max-file-size", "abc"]).is_err());
        assert!(parse(&["review", "dir", "--nope"]).is_err());
        assert!(parse(&["--help", "extra"]).is_err());
    }

    #[test]
    fn help_text_documents_exit_codes_and_rules() {
        let help = help_text();
        for needle in [
            "aries-audit review <path>",
            "EXIT CODES:",
            "QA001",
            "QA002",
            "node_modules",
            "--format <text|json>",
        ] {
            assert!(help.contains(needle), "help text is missing {needle}");
        }
    }

    #[test]
    fn help_text_documents_the_agent_command_and_marks_the_simulation() {
        let help = help_text();
        for needle in [
            "aries-audit agent demo <path>",
            "SIMULATED",
            "AGENT EXIT CODES:",
            "--script <file>",
            "--max-steps <n>",
            "--cancel-after <n>",
        ] {
            assert!(help.contains(needle), "help text is missing {needle}");
        }
    }

    #[test]
    fn agent_demo_defaults_are_stable() {
        let command = parse(&["agent", "demo", "some/dir"]).expect("valid");
        let Command::Agent(args) = command else {
            panic!("expected agent");
        };
        assert_eq!(args.target, PathBuf::from("some/dir"));
        assert_eq!(args.format, Format::Text);
        assert_eq!(args.provider, Provider::Scripted);
        assert_eq!(args.script, None);
        assert_eq!(args.max_steps, DEFAULT_MAX_STEPS);
        assert_eq!(args.cancel_after, None);
        assert_eq!(args.max_file_size, DEFAULT_MAX_FILE_SIZE);
    }

    #[test]
    fn agent_demo_accepts_options_in_any_order() {
        let command = parse(&[
            "agent",
            "demo",
            "--format=json",
            "--script",
            "s.txt",
            "some/dir",
            "--max-steps=3",
            "--cancel-after",
            "2",
            "--max-file-size",
            "1024",
        ])
        .expect("valid");
        let Command::Agent(args) = command else {
            panic!("expected agent");
        };
        assert_eq!(args.target, PathBuf::from("some/dir"));
        assert_eq!(args.format, Format::Json);
        assert_eq!(args.script, Some(PathBuf::from("s.txt")));
        assert_eq!(args.max_steps, 3);
        assert_eq!(args.cancel_after, Some(2));
        assert_eq!(args.max_file_size, 1024);
    }

    #[test]
    fn agent_help_shows_the_global_help() {
        assert_eq!(parse(&["agent", "--help"]), Ok(Command::Help));
        assert_eq!(parse(&["agent", "demo", "--help"]), Ok(Command::Help));
    }

    #[test]
    fn invalid_agent_command_lines_are_rejected() {
        assert!(parse(&["agent"]).is_err(), "subcommand required");
        assert!(
            parse(&["agent", "run", "dir"]).is_err(),
            "unknown subcommand"
        );
        assert!(parse(&["agent", "demo"]).is_err(), "target required");
        assert!(parse(&["agent", "demo", "a", "b"]).is_err(), "extra target");
        assert!(parse(&["agent", "demo", "dir", "--max-steps", "0"]).is_err());
        assert!(parse(&["agent", "demo", "dir", "--max-steps", "65"]).is_err());
        assert!(parse(&["agent", "demo", "dir", "--max-steps", "abc"]).is_err());
        assert!(parse(&["agent", "demo", "dir", "--cancel-after", "0"]).is_err());
        assert!(parse(&["agent", "demo", "dir", "--cancel-after", "x"]).is_err());
        assert!(parse(&["agent", "demo", "dir", "--script"]).is_err());
        assert!(parse(&["agent", "demo", "dir", "--script="]).is_err());
        assert!(parse(&["agent", "demo", "dir", "--nope"]).is_err());
        assert!(parse(&["agent", "demo", "dir", "--format", "xml"]).is_err());
    }

    #[test]
    fn positionals_after_double_dash_are_not_agent_options() {
        let command = parse(&["agent", "demo", "--", "--weird-dir-name"]).expect("valid");
        let Command::Agent(args) = command else {
            panic!("expected agent");
        };
        assert_eq!(args.target, PathBuf::from("--weird-dir-name"));
    }
}
