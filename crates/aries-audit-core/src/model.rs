//! Structured report model shared by the JSON and text renderers.

/// Severity of a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Low,
    Medium,
    High,
}

impl Severity {
    /// Stable lowercase name used in reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// Overall result of one audit run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Every in-scope source file was checked and no rule reported anything.
    Clean,
    /// At least one finding was reported.
    IssuesFound,
    /// No finding was reported, but at least one in-scope file could not be
    /// checked, so the tree must not be called clean.
    Incomplete,
}

impl Outcome {
    /// Stable lowercase name used in reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::IssuesFound => "issues-found",
            Self::Incomplete => "incomplete",
        }
    }

    /// Process exit code that corresponds to the outcome.
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Clean => 0,
            Self::IssuesFound => 1,
            Self::Incomplete => 3,
        }
    }
}

/// One rule violation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Path relative to the target root, always `/` separated.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// 1-based column number when the rule can point at a single position.
    pub column: Option<usize>,
    pub rule_id: &'static str,
    pub severity: Severity,
    pub message: String,
}

/// An entry that was deliberately or unavoidably not analysed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedEntry {
    /// Path relative to the target root, always `/` separated.
    pub path: String,
    /// One of `link`, `not-regular-file`, `too-large`, `invalid-utf8`,
    /// `unreadable`.
    pub reason: &'static str,
    pub detail: String,
}

impl SkippedEntry {
    /// `true` when the skip is a documented scope policy (links, special
    /// files) rather than an unchecked in-scope source file.
    pub fn is_policy_skip(&self) -> bool {
        matches!(self.reason, "link" | "not-regular-file")
    }
}

/// A structural error that prevented part of the tree from being enumerated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorEntry {
    pub path: String,
    pub kind: &'static str,
    pub message: String,
}

/// Deterministic counters for one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Files with a supported source extension found during enumeration.
    pub files_discovered: usize,
    /// Files that were read, decoded and evaluated by every rule.
    pub files_checked: usize,
    /// Entries listed in `skipped`.
    pub files_skipped: usize,
    /// Files with an unsupported extension (never candidates).
    pub files_not_source: usize,
    pub findings: usize,
    pub errors: usize,
    pub rules_evaluated: usize,
}

/// Description of an applied rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleInfo {
    pub id: &'static str,
    pub severity: Severity,
    pub summary: &'static str,
}

/// Full result of one audit run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditReport {
    pub schema_version: u32,
    pub tool_name: &'static str,
    pub tool_version: &'static str,
    pub root: String,
    pub outcome: Outcome,
    /// `true` when every discovered source file was actually checked.
    pub complete: bool,
    pub stats: Stats,
    pub rules: Vec<RuleInfo>,
    pub findings: Vec<Finding>,
    pub skipped: Vec<SkippedEntry>,
    pub errors: Vec<ErrorEntry>,
    pub ignored_directories: Vec<&'static str>,
}

impl AuditReport {
    /// Total order for findings: file, line, column, rule id.
    pub fn sort_findings(&mut self) {
        self.findings.sort_by(|a, b| {
            (
                a.file.as_str(),
                a.line,
                a.column.unwrap_or(0),
                a.rule_id,
                a.message.as_str(),
            )
                .cmp(&(
                    b.file.as_str(),
                    b.line,
                    b.column.unwrap_or(0),
                    b.rule_id,
                    b.message.as_str(),
                ))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_exit_codes_are_stable() {
        assert_eq!(Outcome::Clean.exit_code(), 0);
        assert_eq!(Outcome::IssuesFound.exit_code(), 1);
        assert_eq!(Outcome::Incomplete.exit_code(), 3);
        assert_eq!(Outcome::Incomplete.as_str(), "incomplete");
    }

    #[test]
    fn findings_are_sorted_deterministically() {
        let mut report = AuditReport {
            schema_version: 1,
            tool_name: "aries-audit",
            tool_version: "0.1.0",
            root: "C:/tmp".to_string(),
            outcome: Outcome::IssuesFound,
            complete: true,
            stats: Stats::default(),
            rules: Vec::new(),
            findings: vec![
                Finding {
                    file: "b.rs".to_string(),
                    line: 2,
                    column: Some(1),
                    rule_id: "QA002",
                    severity: Severity::Low,
                    message: "m".to_string(),
                },
                Finding {
                    file: "a.rs".to_string(),
                    line: 9,
                    column: Some(3),
                    rule_id: "QA001",
                    severity: Severity::Low,
                    message: "m".to_string(),
                },
                Finding {
                    file: "a.rs".to_string(),
                    line: 9,
                    column: Some(1),
                    rule_id: "QA001",
                    severity: Severity::Low,
                    message: "m".to_string(),
                },
                Finding {
                    file: "a.rs".to_string(),
                    line: 9,
                    column: None,
                    rule_id: "QA001",
                    severity: Severity::Low,
                    message: "m".to_string(),
                },
            ],
            skipped: Vec::new(),
            errors: Vec::new(),
            ignored_directories: Vec::new(),
        };
        report.sort_findings();
        let keys: Vec<(&str, usize, Option<usize>)> = report
            .findings
            .iter()
            .map(|f| (f.file.as_str(), f.line, f.column))
            .collect();
        assert_eq!(
            keys,
            vec![
                ("a.rs", 9, None),
                ("a.rs", 9, Some(1)),
                ("a.rs", 9, Some(3)),
                ("b.rs", 2, Some(1)),
            ]
        );
    }

    #[test]
    fn policy_skips_are_distinguished() {
        let link = SkippedEntry {
            path: "link".to_string(),
            reason: "link",
            detail: String::new(),
        };
        let big = SkippedEntry {
            path: "big.rs".to_string(),
            reason: "too-large",
            detail: String::new(),
        };
        assert!(link.is_policy_skip());
        assert!(!big.is_policy_skip());
    }
}
