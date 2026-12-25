use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::SourceError;
use crate::models::EngineConfig;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkConfig {
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_min_interval_ms")]
    pub min_interval_ms: u64,
    #[serde(default = "default_max_interval_ms")]
    pub max_interval_ms: u64,
    #[serde(default)]
    pub proxy_url: String,
    #[serde(default)]
    pub allow_private_network: bool,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            timeout_ms: default_timeout_ms(),
            max_retries: default_max_retries(),
            min_interval_ms: default_min_interval_ms(),
            max_interval_ms: default_max_interval_ms(),
            proxy_url: String::new(),
            allow_private_network: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerConfig {
    #[serde(default = "default_max_concurrent_tasks")]
    pub max_concurrent_tasks: usize,
    #[serde(default = "default_progress_throttle_ms")]
    pub progress_throttle_ms: u64,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            max_concurrent_tasks: default_max_concurrent_tasks(),
            progress_throttle_ms: default_progress_throttle_ms(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportConfig {
    #[serde(default = "default_format")]
    pub default_format: String,
    #[serde(default = "default_txt_encoding")]
    pub txt_encoding: String,
    #[serde(default = "default_conversion")]
    pub chinese_conversion: String,
    #[serde(default = "default_indent")]
    pub first_line_indent_em: f32,
    #[serde(default = "default_true")]
    pub embed_images: bool,
    #[serde(default = "default_true")]
    pub archive_existing: bool,
}

impl Default for ExportConfig {
    fn default() -> Self {
        Self {
            default_format: default_format(),
            txt_encoding: default_txt_encoding(),
            chinese_conversion: default_conversion(),
            first_line_indent_em: default_indent(),
            embed_images: true,
            archive_existing: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TomatoSourceConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub api_endpoints: Vec<String>,
    #[serde(default = "default_dir_interval_ms")]
    pub directory_interval_ms: u64,
}

impl Default for TomatoSourceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            api_endpoints: Vec::new(),
            directory_interval_ms: default_dir_interval_ms(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QimaoSourceConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub api_base_url: String,
    #[serde(default)]
    pub chapter_api_base_url: String,
    #[serde(default)]
    pub decrypt_key_hex: String,
    #[serde(default)]
    pub base64_encoded_payload: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SourcesConfig {
    #[serde(default)]
    pub tomato: TomatoSourceConfig,
    #[serde(default)]
    pub qimao: QimaoSourceConfig,
    #[serde(default = "default_rule_paths")]
    pub rule_paths: Vec<String>,
    #[serde(default)]
    pub disabled_rule_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JnovelConfig {
    #[serde(default = "default_data_dir")]
    pub data_dir: String,
    #[serde(default = "default_download_dir")]
    pub download_dir: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub scheduler: SchedulerConfig,
    #[serde(default)]
    pub export: ExportConfig,
    #[serde(default)]
    pub sources: SourcesConfig,
}

impl Default for JnovelConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            download_dir: default_download_dir(),
            log_level: default_log_level(),
            theme: "default".to_string(),
            network: NetworkConfig::default(),
            scheduler: SchedulerConfig::default(),
            export: ExportConfig::default(),
            sources: SourcesConfig {
                rule_paths: default_rule_paths(),
                ..SourcesConfig::default()
            },
        }
    }
}

impl JnovelConfig {
    pub fn to_engine_config(&self) -> EngineConfig {
        EngineConfig {
            data_dir: self.data_dir.clone(),
            download_dir: self.download_dir.clone(),
            log_level: self.log_level.clone(),
            max_concurrent_tasks: self.scheduler.max_concurrent_tasks.max(1),
            progress_throttle_ms: self.scheduler.progress_throttle_ms,
            proxy_url: self.network.proxy_url.clone(),
            allow_private_network: self.network.allow_private_network,
        }
    }

    pub fn from_engine_config(ec: EngineConfig) -> Self {
        Self {
            data_dir: ec.data_dir,
            download_dir: ec.download_dir,
            log_level: ec.log_level,
            scheduler: SchedulerConfig {
                max_concurrent_tasks: ec.max_concurrent_tasks.max(1),
                progress_throttle_ms: ec.progress_throttle_ms,
            },
            network: NetworkConfig {
                proxy_url: ec.proxy_url,
                allow_private_network: ec.allow_private_network,
                ..NetworkConfig::default()
            },
            ..Self::default()
        }
    }
}

pub fn load_config_with_recovery(path: &Path) -> (JnovelConfig, Option<String>) {
    if !path.exists() {
        return (JnovelConfig::default(), None);
    }

    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            return (
                JnovelConfig::default(),
                Some(format!("failed to read config {}: {e}", path.display())),
            );
        }
    };

    match toml::from_str::<JnovelConfig>(&raw) {
        Ok(cfg) => (cfg, None),
        Err(e) => {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let backup = path.with_extension(format!("toml.corrupt.{ts}"));
            let _ = fs::copy(path, &backup);
            (
                JnovelConfig::default(),
                Some(format!(
                    "config parse failed ({e}); backed up corrupt file to {}",
                    backup.display()
                )),
            )
        }
    }
}

pub fn save_config_atomic(path: &Path, config: &JnovelConfig) -> Result<(), SourceError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let serialized = toml::to_string_pretty(config)
        .map_err(|e| SourceError::Config(format!("failed to serialize config: {e}")))?;

    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config".to_string()),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(serialized.as_bytes())?;
        f.sync_all()?;
    }

    // On Windows, fs::rename fails if destination exists on older versions or certain FS flags;
    // try rename directly and fall back to removing destination first if needed.
    if fs::rename(&tmp_path, path).is_err() {
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp_path, path)?;
    }
    // Best-effort owner-only permissions when config may carry proxy URLs or user keys.
    let _ = crate::config_perms::restrict_file_permissions(path);
    Ok(())
}

fn default_timeout_ms() -> u64 {
    15_000
}
fn default_max_retries() -> u32 {
    3
}
fn default_min_interval_ms() -> u64 {
    200
}
fn default_max_interval_ms() -> u64 {
    500
}
fn default_max_concurrent_tasks() -> usize {
    2
}
fn default_progress_throttle_ms() -> u64 {
    100
}
fn default_format() -> String {
    "epub".to_string()
}
fn default_txt_encoding() -> String {
    "utf-8".to_string()
}
fn default_conversion() -> String {
    "keep".to_string()
}
fn default_indent() -> f32 {
    2.0
}
fn default_true() -> bool {
    true
}
fn default_dir_interval_ms() -> u64 {
    800
}
fn default_data_dir() -> String {
    "./data".to_string()
}
fn default_download_dir() -> String {
    "./downloads".to_string()
}
fn default_log_level() -> String {
    "info".to_string()
}
fn default_rule_paths() -> Vec<String> {
    vec!["./config/rules".to_string()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_reloads_config_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let mut cfg = JnovelConfig {
            download_dir: "./my-books".to_string(),
            ..JnovelConfig::default()
        };
        cfg.sources.tomato.api_endpoints = vec!["https://api.example.invalid".to_string()];

        save_config_atomic(&path, &cfg).unwrap();
        let (reloaded, warning) = load_config_with_recovery(&path);
        assert!(warning.is_none());
        assert_eq!(reloaded.download_dir, "./my-books");
        assert_eq!(reloaded.sources.tomato.api_endpoints.len(), 1);
    }

    #[test]
    fn recovers_default_config_and_backs_up_corrupt_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "not valid = [toml").unwrap();

        let (recovered, warning) = load_config_with_recovery(&path);
        assert!(warning.is_some());
        assert_eq!(recovered.export.default_format, "epub");
        let backups = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .count();
        assert_eq!(backups, 1);
    }
}
