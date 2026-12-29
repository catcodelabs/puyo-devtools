use anyhow::{bail, Context, Result};
use pdt_core::{sha256_hex, BatchItemInfo, MergeEntry, PushItem, PushPayload};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub remote: String,
    pub user: String,
    pub token: String,
    pub pushed_repo: String,
}

#[derive(Deserialize)]
struct SlotsResponse {
    #[serde(default)]
    slots: Vec<String>,
}

#[derive(Deserialize)]
struct BatchesResponse {
    #[serde(default)]
    batches: Vec<String>,
}

#[derive(Deserialize)]
struct BatchItemsResponse {
    #[serde(default)]
    items: Vec<BatchItemInfo>,
}

#[derive(Deserialize)]
struct MergeLogResponse {
    #[serde(default)]
    entries: Vec<MergeEntry>,
}

pub fn fetch_pkg_index(remote: &str) -> Result<Vec<String>> {
    let url = format!("{}/pkgindex.txt", remote.trim_end_matches('/'));
    let body = reqwest::blocking::get(&url)?
        .error_for_status()?
        .text()?;
    Ok(body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

pub fn fetch_removed_index(remote: &str) -> Result<(Vec<String>, String)> {
    let url = format!("{}/rmpkgindex.toml", remote.trim_end_matches('/'));
    let body = reqwest::blocking::get(&url)?
        .error_for_status()?
        .text()?;

    let mut pkgs = Vec::new();
    if let Ok(val) = toml::from_str::<toml::Value>(&body) {
        if let Some(arr) = val.get("packages").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    pkgs.push(s.to_string());
                } else if let Some(name) = item.get("name").and_then(|v| v.as_str()) {
                    pkgs.push(name.to_string());
                }
            }
        } else if let Some(arr) = val.get("removed").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(name) = item.get("pkg").and_then(|v| v.as_str()) {
                    pkgs.push(name.to_string());
                }
            }
        } else if let Some(tbl) = val.get("removed").and_then(|v| v.as_table()) {
            pkgs.extend(tbl.keys().cloned());
        }
    }

    if pkgs.is_empty() {
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
                continue;
            }
            if let Some((k, _)) = trimmed.split_once('=') {
                let key = k.trim().trim_matches('"');
                if key == "pkg" || key == "name" {
                    let val = trimmed
                        .split_once('=')
                        .map(|(_, r)| r.trim().trim_matches('"').to_string())
                        .unwrap_or_default();
                    if !val.is_empty() {
                        pkgs.push(val);
                    }
                } else if !key.is_empty() {
                    pkgs.push(key.to_string());
                }
            } else {
                pkgs.push(trimmed.trim_matches('"').to_string());
            }
        }
    }

    pkgs.sort();
    pkgs.dedup();
    Ok((pkgs, body))
}

pub fn fetch_oyup_manifest(remote: &str, pkg: &str) -> Result<String> {
    let slug = pkg.to_lowercase();
    let pkg_url = format!("{}/pkg/{}.oyup", remote.trim_end_matches('/'), slug);
    if let Ok(resp) = reqwest::blocking::get(&pkg_url) {
        if resp.status().is_success() {
            return resp.text().context("failed reading remote .oyup");
        }
    }

    let removed_url = format!("{}/removed/{}.oyup", remote.trim_end_matches('/'), slug);
    reqwest::blocking::get(&removed_url)?
        .error_for_status()?
        .text()
        .context("failed reading remote .oyup from pkg/ or removed/")
}

fn post_action(cfg: &ClientConfig, action: &str, body: serde_json::Value) -> Result<String> {
    if cfg.user.trim().is_empty() || cfg.token.trim().is_empty() {
        bail!("Set X-Pdt-User and Bearer token in the Auth tab first.");
    }
    let url = format!("{}/api.php", cfg.remote.trim_end_matches('/'));
    let client = reqwest::blocking::Client::new();
    let resp = client
        .post(&url)
        .query(&[("action", action)])
        .bearer_auth(&cfg.token)
        .header("X-Pdt-User", &cfg.user)
        .json(&body)
        .send()?;
    let status = resp.status();
    let text = resp.text()?;
    if !status.is_success() {
        bail!("{action} failed ({status}): {text}");
    }
    Ok(text)
}

pub fn fetch_slots(cfg: &ClientConfig) -> Result<Vec<String>> {
    let raw = post_action(
        cfg,
        "slots",
        serde_json::json!({ "pushed_repo": cfg.pushed_repo }),
    )?;
    if let Ok(parsed) = serde_json::from_str::<SlotsResponse>(&raw) {
        return Ok(parsed.slots);
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
        if let Some(arr) = val.get("slots").and_then(|v| v.as_array()) {
            return Ok(arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect());
        }
        if let Some(arr) = val.as_array() {
            return Ok(arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect());
        }
    }
    bail!("Unexpected slots response: {raw}")
}

pub fn fetch_batches(cfg: &ClientConfig, target_user: &str) -> Result<Vec<String>> {
    let raw = post_action(
        cfg,
        "batches",
        serde_json::json!({
            "user": target_user,
            "pushed_repo": cfg.pushed_repo
        }),
    )?;
    if let Ok(parsed) = serde_json::from_str::<BatchesResponse>(&raw) {
        return Ok(parsed.batches);
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
        if let Some(arr) = val.get("batches").and_then(|v| v.as_array()) {
            return Ok(arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect());
        }
        if let Some(arr) = val.as_array() {
            return Ok(arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect());
        }
    }
    bail!("Unexpected batches response: {raw}")
}

pub fn fetch_batch_items(
    cfg: &ClientConfig,
    target_user: &str,
    batch_id: &str,
) -> Result<Vec<BatchItemInfo>> {
    let raw = post_action(
        cfg,
        "batch_items",
        serde_json::json!({
            "user": target_user,
            "pushed_repo": cfg.pushed_repo,
            "batch_id": batch_id
        }),
    )?;
    let parsed: BatchItemsResponse = serde_json::from_str(&raw)?;
    Ok(parsed.items)
}

pub fn fetch_merge_log(
    cfg: &ClientConfig,
    target_user: &str,
) -> Result<HashMap<String, MergeEntry>> {
    let raw = post_action(
        cfg,
        "merge_log",
        serde_json::json!({
            "user": target_user,
            "pushed_repo": cfg.pushed_repo
        }),
    )?;
    let parsed: MergeLogResponse = serde_json::from_str(&raw)?;
    let mut map = HashMap::new();
    for entry in parsed.entries {
        map.insert(entry.timestamp.clone(), entry);
    }
    Ok(map)
}

pub fn push_manifest(cfg: &ClientConfig, pkg: &str, content: &str) -> Result<String> {
    let batch_id = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs()
    );
    let payload = PushPayload {
        pushed_repo: cfg.pushed_repo.clone(),
        batch_id,
        items: vec![PushItem {
            kind: "manifest".into(),
            pkg: pkg.into(),
            sha256: Some(sha256_hex(content)),
            content: Some(content.into()),
        }],
    };
    post_action(cfg, "push", serde_json::to_value(payload)?)
}

pub fn promote_batch(cfg: &ClientConfig, target_user: &str, batch_id: &str) -> Result<String> {
    post_action(
        cfg,
        "promote",
        serde_json::json!({
            "user": target_user,
            "pushed_repo": cfg.pushed_repo,
            "batch_id": batch_id
        }),
    )
}

pub fn clear_removed(cfg: &ClientConfig) -> Result<String> {
    post_action(cfg, "clear_removed", serde_json::json!({}))
}