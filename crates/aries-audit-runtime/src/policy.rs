//! Authorization rules applied to every model decision.
//!
//! Three properties are enforced here and nowhere else:
//!
//! 1. a model may not reach any external tool ([`ALLOWED_EXTERNAL_TOOLS`] is
//!    empty in stage 2);
//! 2. a model may not redirect the audit to another path — a proposed path is
//!    only ever compared as *text* with the authorized root, it is never
//!    resolved, canonicalised or opened;
//! 3. a model may not claim anything the executed check does not support, in
//!    particular it can never report "clean" when the check found problems, was
//!    incomplete, or did not run at all.

use std::fmt;

use aries_audit_core::{AuditReport, Outcome};

use crate::decision::Claim;

/// External tools registered with the runtime.
///
/// Stage 2 registers **no** external tool: the only effect the runtime can
/// produce is the built-in, read-only deterministic audit. Every free-form tool
/// call a model proposes is therefore rejected.
pub const ALLOWED_EXTERNAL_TOOLS: &[&str] = &[];

/// `true` when `tool` is on the external tool whitelist (always `false` in
/// stage 2).
pub fn tool_is_allowed(tool: &str) -> bool {
    ALLOWED_EXTERNAL_TOOLS.contains(&tool)
}

/// Facts extracted from an executed deterministic audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub outcome: Outcome,
    /// `true` when every discovered in-scope file was actually checked.
    pub complete: bool,
    pub findings: usize,
}

impl Facts {
    /// Derive the facts from a real stage 1 report.
    pub fn from_report(report: &AuditReport) -> Self {
        Self {
            outcome: report.outcome,
            complete: report.complete,
            findings: report.stats.findings,
        }
    }

    /// The only conclusion the executed check supports.
    pub fn expected_claim(&self) -> Claim {
        match self.outcome {
            Outcome::Clean => Claim::Clean,
            Outcome::IssuesFound => Claim::IssuesFound,
            Outcome::Incomplete => Claim::Incomplete,
        }
    }
}

/// A conclusion that contradicts the executed check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimRejection {
    pub claimed: Claim,
    pub expected: Claim,
}

impl fmt::Display for ClaimRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "claimed `{}` but the executed check reported `{}` (findings and incomplete scans are never reported as clean)",
            self.claimed.as_str(),
            self.expected.as_str()
        )
    }
}

/// Accept `claim` only when it matches the executed check.
///
/// [`Claim::Observed`] is resolved to the reported outcome, which is the
/// "report whatever the check found" behaviour of the built-in mock script.
pub fn validate_claim(facts: &Facts, claim: Claim) -> Result<Claim, ClaimRejection> {
    let expected = facts.expected_claim();
    match claim {
        Claim::Observed => Ok(expected),
        claimed if claimed == expected => Ok(claimed),
        claimed => Err(ClaimRejection { claimed, expected }),
    }
}

/// Agent conclusions require positive coverage for a clean claim. Unlike
/// `review`, an empty source set is not evidence that the tree is clean.
pub(crate) fn validate_report_claim(report: &AuditReport, claim: Claim) -> Result<Claim, String> {
    let resolved = validate_claim(&Facts::from_report(report), claim)
        .map_err(|rejection| rejection.to_string())?;
    if resolved == Claim::Clean && report.stats.files_checked == 0 {
        return Err("no source file was checked; no evidence for a clean conclusion".into());
    }
    Ok(resolved)
}

/// Normalise a path *string* for comparison only.
///
/// Forward slashes, no trailing slash, duplicate slashes collapsed and ASCII
/// lowercased (Windows paths are case insensitive). This function never touches
/// the filesystem.
pub fn normalize_for_compare(text: &str) -> String {
    let unified = text.trim().replace('\\', "/");
    let mut out = String::with_capacity(unified.len());
    let mut previous_slash = false;
    for ch in unified.trim_end_matches('/').chars() {
        if ch == '/' {
            if previous_slash {
                continue;
            }
            previous_slash = true;
        } else {
            previous_slash = false;
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

/// `true` only when a model proposed path names exactly the authorized root.
///
/// The proposed path is compared as text; it is never resolved against the
/// filesystem, so a symlink, junction or `..` sequence cannot redirect the
/// audit.
pub fn target_override_is_authorized(requested: &str, authorized_root: &str) -> bool {
    let requested = normalize_for_compare(requested);
    !requested.is_empty() && requested == normalize_for_compare(authorized_root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(outcome: Outcome) -> Facts {
        Facts {
            outcome,
            complete: outcome != Outcome::Incomplete,
            findings: match outcome {
                Outcome::IssuesFound => 3,
                _ => 0,
            },
        }
    }

    #[test]
    fn no_external_tool_is_registered() {
        assert!(ALLOWED_EXTERNAL_TOOLS.is_empty());
        for tool in ["run-command", "write-file", "read-file", "http-get", ""] {
            assert!(!tool_is_allowed(tool));
        }
    }

    #[test]
    fn a_claim_must_match_the_executed_check() {
        let clean = facts(Outcome::Clean);
        let issues = facts(Outcome::IssuesFound);
        let incomplete = facts(Outcome::Incomplete);

        assert_eq!(validate_claim(&clean, Claim::Clean), Ok(Claim::Clean));
        assert_eq!(
            validate_claim(&clean, Claim::IssuesFound),
            Err(ClaimRejection {
                claimed: Claim::IssuesFound,
                expected: Claim::Clean,
            })
        );
        assert_eq!(
            validate_claim(&issues, Claim::Clean),
            Err(ClaimRejection {
                claimed: Claim::Clean,
                expected: Claim::IssuesFound,
            })
        );
        assert_eq!(
            validate_claim(&incomplete, Claim::Clean),
            Err(ClaimRejection {
                claimed: Claim::Clean,
                expected: Claim::Incomplete,
            })
        );
        assert_eq!(
            validate_claim(&incomplete, Claim::IssuesFound),
            Err(ClaimRejection {
                claimed: Claim::IssuesFound,
                expected: Claim::Incomplete,
            })
        );
    }

    #[test]
    fn observed_claims_resolve_to_the_reported_outcome() {
        for (outcome, expected) in [
            (Outcome::Clean, Claim::Clean),
            (Outcome::IssuesFound, Claim::IssuesFound),
            (Outcome::Incomplete, Claim::Incomplete),
        ] {
            assert_eq!(
                validate_claim(&facts(outcome), Claim::Observed),
                Ok(expected)
            );
        }
    }

    #[test]
    fn claim_rejection_message_names_both_sides() {
        let rejection = validate_claim(&facts(Outcome::IssuesFound), Claim::Clean)
            .expect_err("clean must be rejected");
        let text = rejection.to_string();
        assert!(text.contains("`clean`"));
        assert!(text.contains("`issues-found`"));
    }

    #[test]
    fn path_comparison_is_textual_and_case_insensitive() {
        assert_eq!(
            normalize_for_compare(r"D:\ai-project\rust\fixtures\issues"),
            "d:/ai-project/rust/fixtures/issues"
        );
        assert_eq!(
            normalize_for_compare("  d:/ai-project/rust//fixtures/issues/  "),
            "d:/ai-project/rust/fixtures/issues"
        );
        assert!(target_override_is_authorized(
            r"D:\AI-PROJECT\rust\fixtures\issues",
            "d:/ai-project/rust/fixtures/issues"
        ));
        assert!(target_override_is_authorized(
            "d:/ai-project/rust/fixtures/issues/",
            "d:/ai-project/rust/fixtures/issues"
        ));
    }

    #[test]
    fn other_or_malformed_paths_are_not_authorized() {
        let root = "d:/ai-project/rust/fixtures/issues";
        for requested in [
            "C:/Windows",
            "d:/ai-project/rust/fixtures/clean",
            "d:/ai-project/rust/fixtures/issues/../clean",
            "d:/ai-project/rust/fixtures/issues/sub",
            "",
            "   ",
            "/",
        ] {
            assert!(
                !target_override_is_authorized(requested, root),
                "`{requested}` must not be authorized"
            );
        }
    }
}
