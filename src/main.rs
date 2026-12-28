use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_REMOTE: &str = "https://voxy.lancat.de/puyo-repo";

#[derive(Parser)]
#[command(name = "pdt", about = "Developer CLI for <pkg>.oyup repositories")]
struct Cli {
    /// Path to local manifest/slot directory
    #[arg(long, default_value = ".")]
    path: PathBuf,

    /// Remote base URL (where pkgindex.txt and the PHP endpoint live)
    #[arg(long, default_value = DEFAULT_REMOTE)]
    remote: String,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Store username and token locally (XDG config)
    Login {
        #[arg(long)]
        user: String,
        #[arg(long)]
        token: String,
    },
    /// Validate one or all <pkg>.oyup templates locally
    Lint {
        pkg: Option<String>,
        #[arg(long, default_value_t = false)]
        strict: bool,
    },
    /// Scaffold a new <pkg>.oyup template
    New {
        pkg: String,
        #[arg(long)]
        source_repo: Option<String>,
    },
    /// Check if <pkg> exists as an exact line in remote pkgindex.txt
    Exists { pkg: String },
    /// Push <pkg>.oyup (or remove:<pkg>) to the user's req/ slot
    Push {
        targets: Vec<String>,
        #[arg(long, default_value = "puyo-repo")]
        pushed_repo: String,
        #[arg(long, default_value_t = false)]
        force_warn: bool,
        #[arg(long, default_value_t = false)]
        dry_run: bool,
    },
    /// [Maintainer/Admin] Promote staged packages from a user's slot
    Promote {
        #[arg(long)]
        user: String,
        #[arg(long, default_value = "puyo-repo")]
        pushed_repo: String,
        #[arg(long)]
        batch: String,
    },
    /// [Admin] Clear rmpkgindex.toml archive
    ClearRemoved,
}

#[derive(Debug, Clone, Deserialize)]
struct OyupManifest {
    oyup: OyupMeta,
    source: OyupSource,
    manifest: Option<OyupEmbeddedManifest>,
}

#[derive(Debug, Clone, Deserialize)]
struct OyupMeta {
    name: String,
    #[allow(dead_code)]
    description: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct OyupSource {
    repo: String,
    #[serde(rename = "ref")]
    #[allow(dead_code)]
    git_ref: Option<String>,
    #[serde(default = "default_manifest_mode")]
    manifest_mode: String, // "fallback" | "override" | "repo_only"
}

fn default_manifest_mode() -> String {
    "fallback".to_string()
}

#[derive(Debug, Clone, Deserialize)]
struct OyupEmbeddedManifest {
    package: OyupPackageSection,
    build: OyupBuildSection,
}

#[derive(Debug, Clone, Deserialize)]
struct OyupPackageSection {
    name: String,
}

#[derive(Debug, Clone, Deserialize)]
struct OyupBuildSection {
    cmd: String,
    binary: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct AuthConfig {
    user: String,
    token: String,
}

#[derive(Debug, Serialize)]
struct PushItem {
    kind: String, // "manifest" | "remove"
    pkg: String,
    sha256: Option<String>,
    content: Option<String>,
}

#[derive(Debug, Serialize)]
struct PushPayload {
    pushed_repo: String,
    batch_id: String,
    items: Vec<PushItem>,
}

#[derive(Debug, Deserialize)]
struct PushResponse {
    ok: bool,
    slot: String,
    warnings: Vec<String>,
    message: Option<String>,
}

fn auth_path() -> Result<PathBuf> {
    let dirs = ProjectDirs::from("de", "lancat", "puyo-devtools")
        .context("could not resolve XDG config directory")?;
    Ok(dirs.config_dir().join("auth.toml"))
}

fn load_auth() -> Result<AuthConfig> {
    let p = auth_path()?;
    let raw = fs::read_to_string(&p)
        .with_context(|| format!("not logged in (missing {}); run `pdt login`", p.display()))?;
    toml::from_str(&raw).context("invalid auth.toml")
}

fn save_auth(cfg: &AuthConfig) -> Result<()> {
    let p = auth_path()?;
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent)?;
    }
    let raw = toml::to_string_pretty(cfg)?;
    fs::write(&p, raw)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600))?;
    }
    println!("saved credentials for '{}' to {}", cfg.user, p.display());
    Ok(())
}

fn sha256_hex(s: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn find_oyup_file(base_dir: &Path, pkg: &str) -> Result<PathBuf> {
    let candidates = [
        base_dir.join(format!("{pkg}.oyup")),
        base_dir.join("oyup").join(format!("{pkg}.oyup")),
    ];
    candidates
        .into_iter()
        .find(|p| p.exists())
        .with_context(|| format!("no {pkg}.oyup found under {}", base_dir.display()))
}

fn discover_oyup_files(base_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for dir in [base_dir.to_path_buf(), base_dir.join("oyup")] {
        if !dir.exists() {
            continue;
        }
        for entry in fs::read_dir(&dir)? {
            let p = entry?.path();
            if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("oyup") {
                out.push(p);
            }
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn lint_file(path: &Path, strict: bool) -> Result<String> {
    let content = fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let parsed: OyupManifest =
        toml::from_str(&content).with_context(|| format!("failed to parse {}", path.display()))?;

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .context("invalid filename")?;
    if parsed.oyup.name != stem {
        bail!(
            "{}: [oyup].name '{}' != filename '{stem}.oyup'",
            path.display(),
            parsed.oyup.name
        );
    }
    if parsed.source.repo.trim().is_empty() {
        bail!("{}: [source].repo is empty", path.display());
    }
    match parsed.source.manifest_mode.as_str() {
        "fallback" | "override" | "repo_only" => {}
        other => bail!("{}: invalid manifest_mode '{other}'", path.display()),
    }
    if parsed.source.manifest_mode == "override" && parsed.manifest.is_none() {
        bail!(
            "{}: manifest_mode = \"override\" requires [manifest]",
            path.display()
        );
    }
    if strict {
        let embedded = parsed.manifest.as_ref().with_context(|| {
            format!("{}: --strict requires an embedded [manifest]", path.display())
        })?;
        if embedded.package.name.trim().is_empty()
            || embedded.build.cmd.trim().is_empty()
            || embedded.build.binary.trim().is_empty()
        {
            bail!(
                "{}: --strict requires non-empty package.name, build.cmd, and build.binary",
                path.display()
            );
        }
    }
    println!("ok: {}", path.display());
    Ok(content)
}

fn cmd_new(base_dir: &Path, pkg: &str, source_repo: Option<String>) -> Result<()> {
    let target = base_dir.join(format!("{pkg}.oyup"));
    if target.exists() {
        bail!("{} already exists", target.display());
    }
    let repo_url =
        source_repo.unwrap_or_else(|| format!("https://github.com/catcodelabs/{pkg}.git"));
    let body = format!(
        r#"[oyup]
name = "{pkg}"
description = "TODO: package description"
tags = ["rust"]

[source]
repo = "{repo_url}"
manifest_mode = "fallback"

[manifest.package]
name = "{pkg}"
version = "0.1.0"
pkgrel = 1
description = "TODO: package description"

[manifest.build]
cmd = "cargo build --release"
binary = "target/release/{pkg}"
binary_name = "{pkg}"
makedepends = ["cargo", "git"]
depends = ["glibc"]
"#
    );
    fs::write(&target, body)?;
    println!("created {}", target.display());
    Ok(())
}

fn cmd_exists(remote: &str, pkg: &str) -> Result<()> {
    let url = format!("{}/pkgindex.txt", remote.trim_end_matches('/'));
    let body = reqwest::blocking::get(&url)?.error_for_status()?.text()?;
    let found = body.lines().any(|line| line.trim() == pkg);
    if found {
        println!("present: {pkg}");
        Ok(())
    } else {
        bail!("missing: {pkg}");
    }
}

fn api_url(remote: &str) -> String {
    format!("{}/api.php", remote.trim_end_matches('/'))
}

fn cmd_push(
    base_dir: &Path,
    remote: &str,
    targets: &[String],
    pushed_repo: &str,
    force_warn: bool,
    dry_run: bool,
) -> Result<()> {
    if targets.is_empty() {
        bail!("specify at least one <pkg> or remove:<pkg>");
    }
    let auth = load_auth()?;
    let mut items = Vec::new();

    for t in targets {
        if let Some(pkg) = t.strip_prefix("remove:") {
            items.push(PushItem {
                kind: "remove".to_string(),
                pkg: pkg.to_string(),
                sha256: None,
                content: None,
            });
        } else {
            let path = find_oyup_file(base_dir, t)?;
            let content = lint_file(&path, false)?;
            let digest = sha256_hex(&content);
            items.push(PushItem {
                kind: "manifest".to_string(),
                pkg: t.to_string(),
                sha256: Some(digest),
                content: Some(content),
            });
        }
    }

    let batch_id = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs()
    );
    let payload = PushPayload {
        pushed_repo: pushed_repo.to_string(),
        batch_id,
        items,
    };

    if dry_run {
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    let client = reqwest::blocking::Client::new();
    let mut req = client
        .post(api_url(remote))
        .query(&[("action", "push")])
        .bearer_auth(&auth.token)
        .header("X-Pdt-User", &auth.user);
    if force_warn {
        req = req.header("X-Pdt-Force-Warn", "1");
    }

    let resp = req.json(&payload).send()?;
    let status = resp.status();
    let text = resp.text()?;
    if !status.is_success() {
        bail!("push failed ({status}): {text}");
    }

    let parsed: PushResponse = serde_json::from_str(&text).context("invalid server JSON")?;
    for w in parsed.warnings {
        eprintln!("warning: {w}");
    }
    println!(
        "staged in {} (ok={}) {}",
        parsed.slot,
        parsed.ok,
        parsed.message.unwrap_or_default()
    );
    Ok(())
}

fn cmd_promote(remote: &str, user: &str, pushed_repo: &str, batch: &str) -> Result<()> {
    let auth = load_auth()?;
    let client = reqwest::blocking::Client::new();
    let resp = client
        .post(api_url(remote))
        .query(&[("action", "promote")])
        .bearer_auth(&auth.token)
        .header("X-Pdt-User", &auth.user)
        .json(&serde_json::json!({
            "user": user,
            "pushed_repo": pushed_repo,
            "batch_id": batch
        }))
        .send()?;
    let status = resp.status();
    let body = resp.text()?;
    if !status.is_success() {
        bail!("promote failed ({status}): {body}");
    }
    println!("{body}");
    Ok(())
}

fn cmd_clear_removed(remote: &str) -> Result<()> {
    let auth = load_auth()?;
    let client = reqwest::blocking::Client::new();
    let resp = client
        .post(api_url(remote))
        .query(&[("action", "clear_removed")])
        .bearer_auth(&auth.token)
        .header("X-Pdt-User", &auth.user)
        .send()?;
    let status = resp.status();
    let body = resp.text()?;
    if !status.is_success() {
        bail!("clear_removed failed ({status}): {body}");
    }
    println!("{body}");
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Login { user, token } => save_auth(&AuthConfig { user, token })?,
        Commands::Lint { pkg, strict } => match pkg {
            Some(name) => {
                let p = find_oyup_file(&cli.path, &name)?;
                lint_file(&p, strict)?;
            }
            None => {
                let files = discover_oyup_files(&cli.path)?;
                if files.is_empty() {
                    bail!("no .oyup files found under {}", cli.path.display());
                }
                for f in files {
                    lint_file(&f, strict)?;
                }
            }
        },
        Commands::New { pkg, source_repo } => cmd_new(&cli.path, &pkg, source_repo)?,
        Commands::Exists { pkg } => cmd_exists(&cli.remote, &pkg)?,
        Commands::Push {
            targets,
            pushed_repo,
            force_warn,
            dry_run,
        } => cmd_push(&cli.path, &cli.remote, &targets, &pushed_repo, force_warn, dry_run)?,
        Commands::Promote {
            user,
            pushed_repo,
            batch,
        } => cmd_promote(&cli.remote, &user, &pushed_repo, &batch)?,
        Commands::ClearRemoved => cmd_clear_removed(&cli.remote)?,
    }
    Ok(())
}
