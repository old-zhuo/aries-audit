//! `aries-audit` command line entry point.
//!
//! Exit codes (see README):
//!   review:      0 clean, 1 findings, 2 usage/invalid input, 3 incomplete scan
//!   agent demo:  0/1/3 concluded (same meaning as review), 2 usage/invalid
//!                input, 4 step budget, 5 model error, 6 cancelled,
//!                7 decision rejected by policy

mod agent;
mod args;

use std::io::{self, Write};
use std::process::ExitCode;

use aries_audit_core::{ScanOptions, VERSION, render_json, render_text, resolve_target, run_audit};

use args::{Command, Format, parse_args};

/// A fatal command line error; always maps to exit code 2.
pub(crate) struct CliError {
    message: String,
    hint: Option<&'static str>,
}

impl CliError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            hint: None,
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            let mut stderr = io::stderr().lock();
            let _ = writeln!(stderr, "error: {}", error.message);
            if let Some(hint) = error.hint {
                let _ = writeln!(stderr, "hint: {hint}");
            }
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<u8, CliError> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let command = parse_args(argv).map_err(|error| CliError {
        message: error.message,
        hint: Some(error.hint),
    })?;

    match command {
        Command::Help => {
            write_stdout(&args::help_text())?;
            Ok(0)
        }
        Command::Version => {
            write_stdout(&format!("aries-audit {VERSION}\n"))?;
            Ok(0)
        }
        Command::Review(review) => {
            let target = resolve_target(&review.target)
                .map_err(|error| CliError::new(format!("{error} ({})", error.kind())))?;
            let options = ScanOptions {
                max_file_size: review.max_file_size,
            };
            let report = run_audit(&target, &options);
            let rendered = match review.format {
                Format::Text => render_text(&report),
                Format::Json => render_json(&report),
            };
            write_stdout(&rendered)?;
            Ok(report.outcome.exit_code())
        }
        Command::Agent(agent) => agent::run_agent(&agent),
    }
}

pub(crate) fn write_stdout(text: &str) -> Result<(), CliError> {
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    handle
        .write_all(text.as_bytes())
        .and_then(|()| handle.flush())
        .map_err(|error| CliError::new(format!("cannot write report to stdout: {error}")))
}
