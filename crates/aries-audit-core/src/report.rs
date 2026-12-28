//! Report renderers: a stable JSON document and a human readable text report.
//!
//! Both renderers are pure functions of [`AuditReport`]; reports never contain
//! timestamps, durations, host names or any other run-to-run varying data.

use std::fmt::Write as _;

use crate::model::AuditReport;

/// Escape a string as a JSON string literal (including the quotes).
pub fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            control if (control as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", control as u32);
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn push_items(out: &mut String, key: &str, items: &[String]) {
    if items.is_empty() {
        let _ = writeln!(out, "  \"{key}\": [],");
        return;
    }
    let _ = writeln!(out, "  \"{key}\": [");
    out.push_str(&items.join(",\n"));
    out.push_str("\n  ],\n");
}

/// Render the report as a deterministic, pretty printed JSON document.
pub fn render_json(report: &AuditReport) -> String {
    let mut out = String::new();
    out.push_str("{\n");
    let _ = writeln!(out, "  \"schema_version\": {},", report.schema_version);
    out.push_str("  \"tool\": {\n");
    let _ = writeln!(out, "    \"name\": {},", json_string(report.tool_name));
    let _ = writeln!(out, "    \"version\": {}", json_string(report.tool_version));
    out.push_str("  },\n");
    out.push_str("  \"target\": {\n");
    let _ = writeln!(out, "    \"root\": {},", json_string(&report.root));
    out.push_str("    \"relative_path_style\": \"forward-slash\"\n");
    out.push_str("  },\n");
    let _ = writeln!(
        out,
        "  \"outcome\": {},",
        json_string(report.outcome.as_str())
    );
    let _ = writeln!(out, "  \"complete\": {},", report.complete);

    out.push_str("  \"stats\": {\n");
    let _ = writeln!(
        out,
        "    \"files_discovered\": {},",
        report.stats.files_discovered
    );
    let _ = writeln!(
        out,
        "    \"files_checked\": {},",
        report.stats.files_checked
    );
    let _ = writeln!(
        out,
        "    \"files_skipped\": {},",
        report.stats.files_skipped
    );
    let _ = writeln!(
        out,
        "    \"files_not_source\": {},",
        report.stats.files_not_source
    );
    let _ = writeln!(out, "    \"findings\": {},", report.stats.findings);
    let _ = writeln!(out, "    \"errors\": {},", report.stats.errors);
    let _ = writeln!(
        out,
        "    \"rules_evaluated\": {}",
        report.stats.rules_evaluated
    );
    out.push_str("  },\n");

    let rules: Vec<String> = report
        .rules
        .iter()
        .map(|rule| {
            let mut item = String::new();
            item.push_str("    {\n");
            let _ = writeln!(item, "      \"id\": {},", json_string(rule.id));
            let _ = writeln!(
                item,
                "      \"severity\": {},",
                json_string(rule.severity.as_str())
            );
            let _ = writeln!(item, "      \"summary\": {}", json_string(rule.summary));
            item.push_str("    }");
            item
        })
        .collect();
    push_items(&mut out, "rules", &rules);

    let findings: Vec<String> = report
        .findings
        .iter()
        .map(|finding| {
            let column = match finding.column {
                Some(column) => column.to_string(),
                None => "null".to_string(),
            };
            let mut item = String::new();
            item.push_str("    {\n");
            let _ = writeln!(item, "      \"file\": {},", json_string(&finding.file));
            let _ = writeln!(item, "      \"line\": {},", finding.line);
            let _ = writeln!(item, "      \"column\": {column},");
            let _ = writeln!(item, "      \"rule_id\": {},", json_string(finding.rule_id));
            let _ = writeln!(
                item,
                "      \"severity\": {},",
                json_string(finding.severity.as_str())
            );
            let _ = writeln!(item, "      \"message\": {}", json_string(&finding.message));
            item.push_str("    }");
            item
        })
        .collect();
    push_items(&mut out, "findings", &findings);

    let skipped: Vec<String> = report
        .skipped
        .iter()
        .map(|entry| {
            let mut item = String::new();
            item.push_str("    {\n");
            let _ = writeln!(item, "      \"path\": {},", json_string(&entry.path));
            let _ = writeln!(item, "      \"reason\": {},", json_string(entry.reason));
            let _ = writeln!(item, "      \"detail\": {}", json_string(&entry.detail));
            item.push_str("    }");
            item
        })
        .collect();
    push_items(&mut out, "skipped", &skipped);

    let errors: Vec<String> = report
        .errors
        .iter()
        .map(|entry| {
            let mut item = String::new();
            item.push_str("    {\n");
            let _ = writeln!(item, "      \"path\": {},", json_string(&entry.path));
            let _ = writeln!(item, "      \"kind\": {},", json_string(entry.kind));
            let _ = writeln!(item, "      \"message\": {}", json_string(&entry.message));
            item.push_str("    }");
            item
        })
        .collect();
    push_items(&mut out, "errors", &errors);

    let ignored: Vec<String> = report
        .ignored_directories
        .iter()
        .map(|name| json_string(name))
        .collect();
    let _ = writeln!(out, "  \"ignored_directories\": [{}]", ignored.join(", "));
    out.push_str("}\n");
    out
}

/// Render the report for a terminal: findings, skipped entries and a summary.
pub fn render_text(report: &AuditReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "aries-audit {} (report schema {})",
        report.tool_version, report.schema_version
    );
    let _ = writeln!(out, "target: {}", report.root);

    let rule_list: Vec<String> = report
        .rules
        .iter()
        .map(|rule| format!("{} ({}): {}", rule.id, rule.severity.as_str(), rule.summary))
        .collect();
    let _ = writeln!(out, "rules: {}", rule_list.join(" | "));
    let _ = writeln!(
        out,
        "ignored directories: {}",
        report.ignored_directories.join(", ")
    );

    if report.findings.is_empty() {
        out.push_str("\nfindings: none\n");
    } else {
        let _ = writeln!(out, "\nfindings ({}):", report.findings.len());
        for finding in &report.findings {
            let location = match finding.column {
                Some(column) => format!("{}:{}:{}", finding.file, finding.line, column),
                None => format!("{}:{}", finding.file, finding.line),
            };
            let _ = writeln!(
                out,
                "  {location}  {} {}  {}",
                finding.rule_id,
                finding.severity.as_str(),
                finding.message
            );
        }
    }

    if !report.skipped.is_empty() {
        let _ = writeln!(out, "\nskipped ({}):", report.skipped.len());
        for entry in &report.skipped {
            let _ = writeln!(out, "  {}  {}  {}", entry.path, entry.reason, entry.detail);
        }
    }

    if !report.errors.is_empty() {
        let _ = writeln!(out, "\nerrors ({}):", report.errors.len());
        for entry in &report.errors {
            let _ = writeln!(out, "  {}  {}  {}", entry.path, entry.kind, entry.message);
        }
    }

    let _ = writeln!(
        out,
        "\nsummary: discovered={} checked={} skipped={} not_source={} findings={} errors={} rules={}",
        report.stats.files_discovered,
        report.stats.files_checked,
        report.stats.files_skipped,
        report.stats.files_not_source,
        report.stats.findings,
        report.stats.errors,
        report.stats.rules_evaluated
    );
    let _ = writeln!(
        out,
        "outcome: {} (complete={})",
        report.outcome.as_str(),
        report.complete
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ErrorEntry, Finding, Outcome, RuleInfo, Severity, SkippedEntry, Stats};

    fn sample_report(message: &str) -> AuditReport {
        AuditReport {
            schema_version: 1,
            tool_name: "aries-audit",
            tool_version: "0.1.0",
            root: "C:/tmp/样例".to_string(),
            outcome: Outcome::IssuesFound,
            complete: true,
            stats: Stats {
                files_discovered: 1,
                files_checked: 1,
                files_skipped: 1,
                files_not_source: 2,
                findings: 1,
                errors: 1,
                rules_evaluated: 2,
            },
            rules: vec![RuleInfo {
                id: "QA001",
                severity: Severity::Low,
                summary: "line ends with trailing whitespace",
            }],
            findings: vec![Finding {
                file: "src/main.rs".to_string(),
                line: 3,
                column: Some(5),
                rule_id: "QA001",
                severity: Severity::Low,
                message: message.to_string(),
            }],
            skipped: vec![SkippedEntry {
                path: "link".to_string(),
                reason: "link",
                detail: "not followed".to_string(),
            }],
            errors: vec![ErrorEntry {
                path: "sub".to_string(),
                kind: "directory-unreadable",
                message: "denied".to_string(),
            }],
            ignored_directories: vec![".git", "node_modules", "target"],
        }
    }

    #[test]
    fn json_escapes_control_characters_and_quotes() {
        let report = sample_report("quote \" backslash \\ tab \t newline \n ctrl \u{1}");
        let json = render_json(&report);
        assert!(
            json.contains(r#""message": "quote \" backslash \\ tab \t newline \n ctrl \u0001""#)
        );
        assert!(json.contains("\"column\": 5"));
        assert!(json.contains("\"root\": \"C:/tmp/样例\""));
    }

    #[test]
    fn json_has_stable_key_order() {
        let json = render_json(&sample_report("m"));
        let order = [
            "\"schema_version\"",
            "\"tool\"",
            "\"target\"",
            "\"outcome\"",
            "\"complete\"",
            "\"stats\"",
            "\"rules\"",
            "\"findings\"",
            "\"skipped\"",
            "\"errors\"",
            "\"ignored_directories\"",
        ];
        // Top level keys are indented with exactly two spaces, which also
        // distinguishes them from same-named keys nested inside `stats`.
        let mut last = 0usize;
        for key in order {
            let needle = format!("\n  {key}");
            let position = json
                .find(&needle)
                .unwrap_or_else(|| panic!("key {key} is missing"));
            assert!(position >= last, "key {key} is out of order");
            last = position;
        }
        assert!(json.ends_with("}\n"));
    }

    #[test]
    fn text_report_lists_findings_and_summary() {
        let text = render_text(&sample_report("m"));
        assert!(text.contains("src/main.rs:3:5  QA001 low  m"));
        assert!(text.contains("outcome: issues-found (complete=true)"));
        assert!(text.contains(
            "summary: discovered=1 checked=1 skipped=1 not_source=2 findings=1 errors=1 rules=2"
        ));
    }
}
