//! CLI front end of the controlled agent runtime.
//!
//! Everything the runtime is allowed to do is decided inside
//! `aries-audit-runtime`; this module only wires the command line to it:
//!
//! 1. validate the target directory with the stage 1 resolver (exit 2 on bad
//!    input, no report written);
//! 2. instantiate a mock or the explicitly enabled HTTP adapter;
//! 3. run one session against the *authorized* target;
//! 4. render the session report and return its exit code.

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::Path;

use aries_audit_core::{ScanOptions, resolve_target};
use aries_audit_runtime::{
    CancelToken, DecisionProvider, ObservingMockModel, Phase, ScriptedMockModel, SessionConfig,
    StepObserver, render_session_json, render_session_text, run_session,
};

use crate::args::{AgentArgs, Format, Provider};
use crate::{CliError, write_stdout};

/// Largest accepted mock script, in bytes.
const MAX_SCRIPT_BYTES: u64 = 65_536;

/// Step observer that implements the deterministic `--cancel-after <n>` demo:
/// it flips the cancel token once `n` decisions have been consumed, so the
/// loop stops at the top of its next iteration.
struct CliObserver {
    token: CancelToken,
    cancel_after: Option<u32>,
}

impl StepObserver for CliObserver {
    fn on_step(&mut self, step: u32, _phase: Phase) {
        if let Some(after) = self.cancel_after {
            if step >= after {
                self.token.cancel();
            }
        }
    }
}

/// Run an agent session and return the process exit code.
pub(crate) fn run_agent(args: &AgentArgs) -> Result<u8, CliError> {
    let target = resolve_target(&args.target).map_err(|error| match args.provider {
        Provider::Http(_) => CliError::new("invalid model audit target directory"),
        _ => CliError::new(format!("{error} ({})", error.kind())),
    })?;
    let token = CancelToken::new();
    let mut model: Box<dyn DecisionProvider> = match &args.provider {
        Provider::Scripted => Box::new(match &args.script {
            Some(path) => ScriptedMockModel::from_script_text("file", &read_script(path)?),
            None => ScriptedMockModel::default_model(),
        }),
        Provider::Observing => Box::new(ObservingMockModel),
        Provider::Http(path) => {
            let config = aries_audit_model::Config::load(path).map_err(CliError::new)?;
            let stop = token.clone();
            ctrlc::set_handler(move || stop.cancel())
                .map_err(|_| CliError::new("cannot install cancellation handler"))?;
            // Bound stderr even if a server sends one-byte deltas. Show the
            // first two increments promptly, then only one per 128-byte bucket.
            let mut last_step = 0;
            let mut deltas = 0;
            let mut bucket = 0;
            let progress = move |step, bytes| {
                if step != last_step {
                    deltas = 0;
                    last_step = step;
                }
                deltas += 1;
                if deltas > 2 && bytes / 128 == bucket {
                    return;
                }
                bucket = bytes / 128;
                let _ = writeln!(io::stderr().lock(), "model step={step} bytes={bytes}");
            };
            Box::new(
                aries_audit_model::ModelProvider::new(config, token.clone(), progress)
                    .map_err(CliError::new)?,
            )
        }
    };

    let config = SessionConfig {
        max_steps: args.max_steps,
        scan: ScanOptions {
            max_file_size: args.max_file_size,
        },
        cancel: token,
    };
    let mut observer = CliObserver {
        token: config.cancel.clone(),
        cancel_after: args.cancel_after,
    };

    let outcome = run_session(&target, &config, model.as_mut(), &mut observer);
    let rendered = match args.format {
        Format::Text => render_session_text(&outcome),
        Format::Json => render_session_json(&outcome),
    };
    write_stdout(&rendered)?;
    Ok(outcome.exit_code())
}

/// Read a mock script: bounded size, strict UTF-8, read only.
fn read_script(path: &Path) -> Result<String, CliError> {
    let metadata = fs::metadata(path).map_err(|error| {
        CliError::new(format!(
            "cannot read script file {}: {error}",
            path.display()
        ))
    })?;
    if !metadata.is_file() {
        return Err(CliError::new(format!(
            "script path is not a file: {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_SCRIPT_BYTES {
        return Err(CliError::new(format!(
            "script file is too large: {} bytes (limit {MAX_SCRIPT_BYTES})",
            metadata.len()
        )));
    }
    // Enforce the bound during the read, even if the file grew after metadata().
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_SCRIPT_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| {
            CliError::new(format!(
                "cannot read script file {}: {error}",
                path.display()
            ))
        })?;
    if bytes.len() as u64 > MAX_SCRIPT_BYTES {
        return Err(CliError::new(format!(
            "script file is too large: {} bytes (limit {MAX_SCRIPT_BYTES})",
            bytes.len()
        )));
    }
    String::from_utf8(bytes).map_err(|_| {
        CliError::new(format!(
            "script file is not valid UTF-8: {}",
            path.display()
        ))
    })
}
