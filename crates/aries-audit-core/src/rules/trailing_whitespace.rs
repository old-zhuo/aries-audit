//! `QA001`: lines that end with spaces or tabs.

use super::{FileContext, Rule, Violation, text_lines};
use crate::model::Severity;

/// Reports every line whose last characters are space or tab characters.
pub struct TrailingWhitespace;

impl Rule for TrailingWhitespace {
    fn id(&self) -> &'static str {
        "QA001"
    }

    fn severity(&self) -> Severity {
        Severity::Low
    }

    fn summary(&self) -> &'static str {
        "line ends with trailing whitespace"
    }

    fn check(&self, file: &FileContext<'_>) -> Vec<Violation> {
        let mut violations = Vec::new();
        for (number, line) in text_lines(file.text) {
            let trimmed = line.trim_end_matches([' ', '\t']);
            if trimmed.len() == line.len() {
                continue;
            }
            let kept_chars = trimmed.chars().count();
            let trailing_chars = line.chars().count() - kept_chars;
            violations.push(Violation {
                line: number,
                column: Some(kept_chars + 1),
                message: format!(
                    "line ends with {trailing_chars} trailing whitespace character(s)"
                ),
            });
        }
        violations
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &str) -> Vec<Violation> {
        let rule = TrailingWhitespace;
        rule.check(&FileContext {
            rel_path: "sample.rs",
            text,
        })
    }

    #[test]
    fn reports_each_offending_line_once() {
        let violations = check("fn a() {   \n\tlet x = 1;\t\n}\n");
        assert_eq!(violations.len(), 2);
        assert_eq!(violations[0].line, 1);
        assert_eq!(violations[0].column, Some(9));
        assert_eq!(
            violations[0].message,
            "line ends with 3 trailing whitespace character(s)"
        );
        assert_eq!(violations[1].line, 2);
        assert_eq!(violations[1].column, Some(12));
        assert_eq!(
            violations[1].message,
            "line ends with 1 trailing whitespace character(s)"
        );
    }

    #[test]
    fn clean_text_produces_nothing() {
        assert!(check("fn main() {\n    println!(\"ok\");\n}\n").is_empty());
    }

    #[test]
    fn crlf_and_missing_final_newline_are_handled() {
        let violations = check("let a = 1;  \r\nlet b = 2;");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].line, 1);
        assert_eq!(violations[0].column, Some(11));
    }

    #[test]
    fn whitespace_only_line_points_at_column_one() {
        let violations = check("   \n");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].column, Some(1));
        assert_eq!(
            violations[0].message,
            "line ends with 3 trailing whitespace character(s)"
        );
    }

    #[test]
    fn column_counts_characters_not_bytes() {
        let violations = check("// 中文  \n");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].column, Some(6));
    }
}
