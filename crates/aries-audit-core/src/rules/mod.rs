//! Rule registry and shared text helpers.
//!
//! Rules are pure functions over the decoded file text: they receive no
//! filesystem handle, no process handle and no network access, which keeps the
//! audit deterministic and side-effect free.

pub mod missing_final_newline;
pub mod trailing_whitespace;

use crate::model::{Finding, RuleInfo, Severity};

/// A rule violation before it is attributed to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// 1-based line number.
    pub line: usize,
    /// 1-based character column when a single position can be pointed at.
    pub column: Option<usize>,
    pub message: String,
}

/// The file a rule is asked to inspect.
#[derive(Debug, Clone, Copy)]
pub struct FileContext<'a> {
    /// Path relative to the target root, `/` separated.
    pub rel_path: &'a str,
    /// Decoded file text.
    pub text: &'a str,
}

/// A code quality rule.
pub trait Rule {
    /// Stable rule identifier, for example `QA001`.
    fn id(&self) -> &'static str;
    fn severity(&self) -> Severity;
    /// One line description shown in reports and `--help`.
    fn summary(&self) -> &'static str;
    /// Inspect one file and return all violations found.
    fn check(&self, file: &FileContext<'_>) -> Vec<Violation>;
}

/// The rule set applied by stage 1, ordered by rule id.
pub fn default_rules() -> Vec<Box<dyn Rule>> {
    vec![
        Box::new(trailing_whitespace::TrailingWhitespace),
        Box::new(missing_final_newline::MissingFinalNewline),
    ]
}

/// Metadata of the rules that will be evaluated, in evaluation order.
pub fn rule_infos(rules: &[Box<dyn Rule>]) -> Vec<RuleInfo> {
    rules
        .iter()
        .map(|rule| RuleInfo {
            id: rule.id(),
            severity: rule.severity(),
            summary: rule.summary(),
        })
        .collect()
}

/// Run every rule over one file and attribute the violations.
pub fn evaluate(rules: &[Box<dyn Rule>], file: &FileContext<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for rule in rules {
        for violation in rule.check(file) {
            findings.push(Finding {
                file: file.rel_path.to_string(),
                line: violation.line,
                column: violation.column,
                rule_id: rule.id(),
                severity: rule.severity(),
                message: violation.message,
            });
        }
    }
    findings
}

/// Split `text` into `(1-based line number, line text)` pairs.
///
/// Both `\n` and `\r\n` line endings are handled, the terminator is not part of
/// the returned line text, and a trailing terminator does not produce an extra
/// empty line.
pub fn text_lines(text: &str) -> Vec<(usize, &str)> {
    text.split_inclusive('\n')
        .enumerate()
        .map(|(index, chunk)| {
            let line = chunk.strip_suffix('\n').unwrap_or(chunk);
            let line = line.strip_suffix('\r').unwrap_or(line);
            (index + 1, line)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_lines_handles_both_line_endings() {
        assert_eq!(text_lines("a\nb\n"), vec![(1, "a"), (2, "b")]);
        assert_eq!(text_lines("a\r\nb\r\n"), vec![(1, "a"), (2, "b")]);
        assert_eq!(text_lines("a\nb"), vec![(1, "a"), (2, "b")]);
        assert_eq!(text_lines("a\n\n"), vec![(1, "a"), (2, "")]);
        assert!(text_lines("").is_empty());
    }

    #[test]
    fn default_rules_are_stable_and_sorted_by_id() {
        let rules = default_rules();
        let ids: Vec<&str> = rules.iter().map(|rule| rule.id()).collect();
        assert_eq!(ids, vec!["QA001", "QA002"]);
        let infos = rule_infos(&rules);
        assert_eq!(infos.len(), 2);
        assert_eq!(infos[0].severity, Severity::Low);
    }
}
