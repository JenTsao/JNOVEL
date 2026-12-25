use std::fs;
use std::path::Path;

use jnovel_core::{HttpClient, HttpClientConfig, RequestCtx, SourceError};
use reqwest::Method;
use serde::{Deserialize, Serialize};

use crate::rule_schema::{RuleDefinition, parse_rules_json, validate_rule};

const MAX_RULE_BUNDLE_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleImportOutcome {
    pub imported: usize,
    pub skipped: usize,
    pub saved_files: Vec<String>,
    pub warnings: Vec<String>,
}

/// Downloads a JSON rule bundle from a user-supplied URL (SSRF-guarded, 5 MB cap),
/// validates every rule against Schema v1, and writes valid rules into `rules_dir`.
pub async fn import_rules_from_url(
    url: &str,
    rules_dir: &Path,
    ctx: &RequestCtx,
) -> Result<RuleImportOutcome, SourceError> {
    let client = HttpClient::new(HttpClientConfig {
        timeout_ms: ctx.timeout_ms.clamp(3_000, 20_000),
        max_retries: 1,
        proxy_url: ctx.proxy_url.clone(),
        allow_private_network: ctx.allow_private_network,
        ..HttpClientConfig::default()
    })?;
    let resp = client
        .fetch_text(Method::GET, url, None, &[], None, None, &[], None)
        .await?;
    if resp.body.len() > MAX_RULE_BUNDLE_BYTES {
        return Err(SourceError::Config(format!(
            "rule bundle exceeds max size ({} bytes > {MAX_RULE_BUNDLE_BYTES})",
            resp.body.len()
        )));
    }
    import_rules_from_json(&resp.body, rules_dir)
}

pub fn import_rules_from_json(
    raw_json: &str,
    rules_dir: &Path,
) -> Result<RuleImportOutcome, SourceError> {
    let rules = parse_rules_json(raw_json)?;
    save_validated_rules(&rules, rules_dir)
}

fn save_validated_rules(
    rules: &[RuleDefinition],
    rules_dir: &Path,
) -> Result<RuleImportOutcome, SourceError> {
    fs::create_dir_all(rules_dir)?;
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut saved_files = Vec::new();
    let mut warnings = Vec::new();

    for rule in rules {
        let errs = validate_rule(rule);
        if !errs.is_empty() {
            skipped += 1;
            warnings.push(format!("skipped '{}': {}", rule.id, errs.join("; ")));
            continue;
        }
        let path = rules_dir.join(format!("{}.json", rule.id));
        let pretty = serde_json::to_string_pretty(rule)
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        fs::write(&path, pretty)?;
        saved_files.push(path.to_string_lossy().into_owned());
        imported += 1;
    }

    Ok(RuleImportOutcome {
        imported,
        skipped,
        saved_files,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_valid_rules_and_skips_invalid_entries() {
        let dir = tempfile::tempdir().unwrap();
        let raw = r#"[
          {
            "id": "valid-demo",
            "name": "Valid Demo",
            "url": "https://example.org/",
            "toc": { "item": "ul > li > a" },
            "chapter": { "content": "div#content" }
          },
          {
            "id": "",
            "name": "Broken",
            "url": "bad-url"
          }
        ]"#;
        let outcome = import_rules_from_json(raw, dir.path()).unwrap();
        assert_eq!(outcome.imported, 1);
        assert_eq!(outcome.skipped, 1);
        assert!(dir.path().join("valid-demo.json").is_file());
        assert_eq!(outcome.warnings.len(), 1);
    }
}
