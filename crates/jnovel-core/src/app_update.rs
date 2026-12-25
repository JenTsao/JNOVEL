use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::SourceError;
use crate::http::{HttpClient, HttpClientConfig};

pub const DEFAULT_UPDATE_REPO_OWNER: &str = "JenTsao";
pub const DEFAULT_UPDATE_REPO_NAME: &str = "JNOVEL";

const UPDATE_STATE_FILE: &str = ".jnovel_update_state.json";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    pub html_url: Option<String>,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckReport {
    pub current_version: String,
    pub latest: ReleaseInfo,
    pub is_new_version: bool,
    pub is_dismissed: bool,
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
struct LocalUpdateState {
    dismissed_release_tag: Option<String>,
}

fn state_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join(UPDATE_STATE_FILE)
}

fn load_state(data_dir: &Path) -> LocalUpdateState {
    let Ok(raw) = fs::read_to_string(state_path(data_dir)) else {
        return LocalUpdateState::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_state(data_dir: &Path, state: &LocalUpdateState) -> Result<(), SourceError> {
    fs::create_dir_all(data_dir)?;
    let raw = serde_json::to_string_pretty(state)
        .map_err(|e| SourceError::Serialization(format!("serialize update state: {e}")))?;
    fs::write(state_path(data_dir), raw)?;
    Ok(())
}

pub fn dismiss_release_tag(data_dir: &Path, tag: &str) -> Result<(), SourceError> {
    let mut state = load_state(data_dir);
    let trimmed = tag.trim();
    state.dismissed_release_tag = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    };
    save_state(data_dir, &state)
}

pub fn dismissed_release_tag(data_dir: &Path) -> Option<String> {
    load_state(data_dir).dismissed_release_tag
}

/// Parses a `v?MAJOR.MINOR.PATCH` version string into a numeric tuple.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let s = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim());
    let core = s.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(next)) => next > cur,
        _ => candidate.trim() != current.trim(),
    }
}

/// Checks GitHub Releases API for a newer version of `owner/repo` without sending telemetry.
pub async fn check_github_release_update(
    data_dir: &Path,
    current_version: &str,
    owner: &str,
    repo: &str,
    proxy_url: Option<String>,
    allow_private_network: bool,
) -> Result<UpdateCheckReport, SourceError> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    check_release_update_url(
        data_dir,
        current_version,
        &url,
        proxy_url,
        allow_private_network,
    )
    .await
}

pub async fn check_release_update_url(
    data_dir: &Path,
    current_version: &str,
    release_api_url: &str,
    proxy_url: Option<String>,
    allow_private_network: bool,
) -> Result<UpdateCheckReport, SourceError> {
    let client = HttpClient::new(HttpClientConfig {
        timeout_ms: 8_000,
        max_retries: 1,
        proxy_url,
        allow_private_network,
        ..HttpClientConfig::default()
    })?;
    let headers = vec![
        (
            "Accept".to_string(),
            "application/vnd.github+json".to_string(),
        ),
        (
            "User-Agent".to_string(),
            format!(
                "Jnovel/{current_version} (+https://github.com/{DEFAULT_UPDATE_REPO_OWNER}/{DEFAULT_UPDATE_REPO_NAME})"
            ),
        ),
    ];
    let resp = client
        .fetch_text(
            reqwest::Method::GET,
            release_api_url,
            None,
            &headers,
            None,
            None,
            &[],
            None,
        )
        .await?;
    let latest: ReleaseInfo = serde_json::from_str(&resp.body)
        .map_err(|e| SourceError::Serialization(format!("invalid release JSON: {e}")))?;

    let is_new = is_newer_version(current_version, &latest.tag_name);
    let dismissed = dismissed_release_tag(data_dir)
        .as_deref()
        .is_some_and(|tag| tag == latest.tag_name.trim());

    Ok(UpdateCheckReport {
        current_version: current_version.to_string(),
        latest,
        is_new_version: is_new,
        is_dismissed: dismissed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_persists_dismissed_tag() {
        assert_eq!(parse_semver("v0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_semver("1.2.3-rc.1"), Some((1, 2, 3)));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));

        let dir = tempfile::tempdir().unwrap();
        assert!(dismissed_release_tag(dir.path()).is_none());
        dismiss_release_tag(dir.path(), "v0.2.0").unwrap();
        assert_eq!(dismissed_release_tag(dir.path()).as_deref(), Some("v0.2.0"));
        dismiss_release_tag(dir.path(), "").unwrap();
        assert!(dismissed_release_tag(dir.path()).is_none());
    }
}
