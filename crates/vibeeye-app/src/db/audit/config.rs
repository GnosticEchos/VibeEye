use std::collections::{BTreeMap, BTreeSet};

use super::{AuditReport, AuditRuleDisposition};

pub fn config_snippet(
    report: &AuditReport,
    domain: Option<&str>,
    include_review_rules: bool,
) -> String {
    let mut scopes: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for finding in &report.actionable {
        if finding.rule_disposition == AuditRuleDisposition::None {
            continue;
        }
        if !include_review_rules && finding.rule_disposition != AuditRuleDisposition::Fallback {
            continue;
        }
        for host in &finding.hosts {
            let scope = match domain {
                Some(domain) if host_in_domain(host, domain) => {
                    ("domain".to_string(), domain.to_string())
                }
                _ => ("subdomain".to_string(), host.clone()),
            };
            let rules = scopes.entry(scope).or_default();
            rules.extend(finding.suggested_rules.iter().cloned());
        }
    }
    let mut output = String::new();
    for ((scope, host), rules) in scopes {
        if rules.is_empty() {
            continue;
        }
        output.push_str(&format!("[{}.{}]\n", scope, toml_string(&host)));
        output.push_str("exclude = [\n");
        for rule in rules {
            output.push_str(&format!("  {},\n", toml_string(&rule)));
        }
        output.push_str("]\n\n");
    }
    output
}

fn host_in_domain(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

fn toml_string(value: &str) -> String {
    toml::Value::String(value.to_string()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::audit::{AuditFinding, AuditKind};

    fn finding(host: &str, disposition: AuditRuleDisposition, rule: &str) -> AuditFinding {
        AuditFinding {
            kind: AuditKind::Locale,
            label: "/ko/".to_string(),
            score: 80,
            confidence: 0.9,
            url_count: 1,
            stored_page_count: 1,
            stored_chunk_count: 1,
            rejected_url_count: 0,
            attempted_url_count: 1,
            edge_count: 0,
            failure_rate: 0.0,
            hosts: vec![host.to_string()],
            examples: Vec::new(),
            signals: Vec::new(),
            rationale: String::new(),
            recommended_action: String::new(),
            rule_disposition: disposition,
            suggested_rules: vec![rule.to_string()],
        }
    }

    fn report(findings: Vec<AuditFinding>) -> AuditReport {
        AuditReport {
            group: "test".to_string(),
            page_count: 0,
            chunk_count: 0,
            crawl_url_count: 0,
            discovered_count: 0,
            pages_without_chunks: 0,
            orphan_chunk_count: 0,
            actionable_count: findings.len(),
            actionable: findings,
            already_handled: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    #[test]
    fn snippet_groups_fallback_rules_by_domain() {
        let value = report(vec![
            finding("v1.example.com", AuditRuleDisposition::Fallback, "/ko/"),
            finding("v2.example.com", AuditRuleDisposition::Fallback, "/zh-cn/"),
        ]);
        let snippet = config_snippet(&value, Some("example.com"), false);
        assert!(snippet.contains("[domain.\"example.com\"]"));
        assert!(snippet.contains("\"/ko/\""));
        assert!(snippet.contains("\"/zh-cn/\""));
        assert!(!snippet.contains("[subdomain."));
    }

    #[test]
    fn snippet_excludes_review_rules_by_default() {
        let value = report(vec![finding(
            "example.com",
            AuditRuleDisposition::Review,
            "/blog/",
        )]);
        assert!(config_snippet(&value, None, false).is_empty());
        assert!(config_snippet(&value, None, true).contains("/blog/"));
    }

    #[test]
    fn snippet_uses_exact_host_without_domain() {
        let value = report(vec![finding(
            "v1.example.com",
            AuditRuleDisposition::Fallback,
            "/ko/",
        )]);
        let snippet = config_snippet(&value, None, false);
        assert!(snippet.contains("[subdomain.\"v1.example.com\"]"));
    }
}
