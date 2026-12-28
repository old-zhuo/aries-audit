//! Input validation: turn a user supplied path into a validated [`Target`].

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::AuditError;

/// A validated audit target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Fully resolved directory that is actually enumerated.
    pub canonical_root: PathBuf,
    /// Normalised, user facing representation of the root (forward slashes,
    /// no Windows verbatim prefix). Used in reports so output stays stable.
    pub display_root: String,
}

/// Validate `input` and resolve it to an audit target.
pub fn resolve_target(input: &Path) -> Result<Target, AuditError> {
    if input.as_os_str().is_empty() {
        return Err(AuditError::InvalidInput {
            detail: "target path is empty".to_string(),
        });
    }
    if input.to_string_lossy().contains('\0') {
        return Err(AuditError::InvalidInput {
            detail: "target path contains a NUL byte".to_string(),
        });
    }

    // `symlink_metadata` only inspects the entry itself, so a dangling link or a
    // missing path is reported instead of being silently followed.
    if let Err(err) = fs::symlink_metadata(input) {
        return Err(classify_io(input, err));
    }

    let canonical_root = match fs::canonicalize(input) {
        Ok(path) => path,
        Err(err) => return Err(classify_io(input, err)),
    };

    let metadata = match fs::metadata(&canonical_root) {
        Ok(metadata) => metadata,
        Err(err) => return Err(classify_io(input, err)),
    };
    if !metadata.is_dir() {
        return Err(AuditError::NotADirectory {
            path: input.to_path_buf(),
        });
    }

    let display_root = normalize_path(&canonical_root);
    Ok(Target {
        canonical_root,
        display_root,
    })
}

fn classify_io(input: &Path, err: io::Error) -> AuditError {
    match err.kind() {
        io::ErrorKind::NotFound => AuditError::PathNotFound {
            path: input.to_path_buf(),
        },
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => AuditError::InvalidInput {
            detail: format!("{}: {err}", input.display()),
        },
        _ => AuditError::RootUnreadable {
            path: input.to_path_buf(),
            source: err,
        },
    }
}

/// Render a path for reports: strip the Windows verbatim prefix and use `/`.
pub fn normalize_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    };
    stripped.replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_path_uses_forward_slashes() {
        assert_eq!(
            normalize_path(Path::new(r"D:\ai-project\rust")),
            "D:/ai-project/rust"
        );
        assert_eq!(
            normalize_path(Path::new(r"\\?\D:\ai-project\rust")),
            "D:/ai-project/rust"
        );
        assert_eq!(
            normalize_path(Path::new(r"\\?\UNC\server\share\dir")),
            "//server/share/dir"
        );
    }

    #[test]
    fn empty_input_is_rejected() {
        let err = resolve_target(Path::new("")).expect_err("empty path must fail");
        assert_eq!(err.kind(), "invalid-input");
    }

    #[test]
    fn nul_byte_input_is_rejected() {
        let err = resolve_target(Path::new("C:/bad\0path")).expect_err("NUL must fail");
        assert_eq!(err.kind(), "invalid-input");
    }

    #[test]
    fn missing_path_is_rejected() {
        let missing = std::env::temp_dir().join("aries-audit-definitely-missing-dir");
        let err = resolve_target(&missing).expect_err("missing path must fail");
        assert_eq!(err.kind(), "path-not-found");
    }

    #[test]
    fn file_path_is_rejected_as_not_a_directory() {
        let file = std::env::temp_dir().join("aries-audit-target-is-file.txt");
        fs::write(&file, b"not a directory").expect("write temp file");
        let err = resolve_target(&file).expect_err("file must fail");
        assert_eq!(err.kind(), "not-a-directory");
        let _ = fs::remove_file(&file);
    }
}
