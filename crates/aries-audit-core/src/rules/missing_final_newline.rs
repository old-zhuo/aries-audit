//! `QA002`: text files that do not end with a newline.

use super::{FileContext, Rule, Violation, text_lines};
use crate::model::Severity;

/// Reports files whose last line is not terminated by `\n`.
pub struct MissingFinalNewline;

impl Rule for MissingFinalNewline {
    fn id(&self) -> &'static str {
        "QA002"
    }

    fn severity(&self) -> Severity {
        Severity::Low
    }

    fn summary(&self) -> &'static str {
        "file does not end with a newline"
    }

    fn check(&self, file: &FileContext<'_>) -> Vec<Violation> {
        if file.text.is_empty() || file.text.ends_with('\n') {
            return Vec::new();
        }
        let last_line = text_lines(file.text).len().max(1);
        vec![Violation {
            line: last_line,
            column: None,
            message: "file does not end with a newline".to_string(),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &str) -> Vec<Violation> {
        let rule = MissingFinalNewline;
        rule.check(&FileContext {
            rel_path: "sample.rs",
            text,
        })
    }

    #[test]
    fn reports_last_line_when_terminator_is_missing() {
        let violations = check("line one\nline two");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].line, 2);
        assert_eq!(violations[0].column, None);
    }

    #[test]
    fn terminated_or_empty_text_is_clean() {
        assert!(check("line one\n").is_empty());
        assert!(check("line one\r\n").is_empty());
        assert!(check("").is_empty());
    }
}
