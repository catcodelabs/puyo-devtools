use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AuthConfig {
    pub remote: Option<String>,
    pub user: Option<String>,
    pub token: Option<String>,
    pub pushed_repo: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PushItem {
    pub kind: String, // "manifest" | "remove"
    pub pkg: String,
    pub sha256: Option<String>,
    pub content: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PushPayload {
    pub pushed_repo: String,
    pub batch_id: String,
    pub items: Vec<PushItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MergeEntry {
    pub timestamp: String,
    pub utc: String,
    #[serde(default)]
    pub changes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BatchItemInfo {
    pub kind: String, // "manifest" | "remove"
    pub pkg: String,
    pub file: String,
}

pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn auth_config_path() -> Option<PathBuf> {
    ProjectDirs::from("de", "lancat", "pdt").map(|d| d.config_dir().join("auth.toml"))
}

pub fn load_auth_config() -> Result<AuthConfig> {
    let Some(path) = auth_config_path() else {
        return Ok(AuthConfig::default());
    };
    if !path.exists() {
        return Ok(AuthConfig::default());
    }
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("failed reading {}", path.display()))?;
    toml::from_str(&raw).with_context(|| format!("failed parsing {}", path.display()))
}

pub fn save_auth_config(cfg: &AuthConfig) -> Result<()> {
    let Some(path) = auth_config_path() else {
        anyhow::bail!("could not resolve XDG config directory");
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let serialized = toml::to_string_pretty(cfg)?;
    fs::write(&path, serialized)?;
    Ok(())
}

pub fn lint_oyup_content(content: &str) -> Vec<String> {
    let mut issues = Vec::new();
    if content.trim().is_empty() {
        issues.push("manifest is empty".into());
        return issues;
    }
    if !content.contains("[oyup]") {
        issues.push("missing [oyup] section".into());
    }
    if !content.contains("[source]") {
        issues.push("missing [source] section".into());
    }
    if let Err(e) = toml::from_str::<toml::Value>(content) {
        issues.push(format!("invalid TOML: {e}"));
    }
    issues
}

pub fn scaffold_oyup(name: &str, source_repo: &str) -> String {
    format!(
        r#"[oyup]
name = "{name}"
description = "Package recipe for {name}"
tags = []

[source]
repo = "{source_repo}"
ref = "main"
manifest_mode = "fallback"
"#
    )
}