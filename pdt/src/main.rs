use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use pdt_core::{
    lint_oyup_content, load_auth_config, save_auth_config, scaffold_oyup, sha256_hex, AuthConfig,
    PushItem, PushPayload,
};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_REMOTE: &str = "https://voxy.lancat.de/puyo-repo";
const DEFAULT_REPO: &str = "puyo-repo";

#[derive(Parser)]
#[command(name = "pdt", version, about = "puyo-repo developer tools CLI")]
struct Cli {
    #[arg(long)]
    path: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Login {
        #[arg(long)]
        user: String,
        #[arg(long)]
        token: String,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        pushed_repo: Option<String>,
    },
    New {
        pkg: String,
        #[arg(long)]
        source_repo: String,
    },
    Lint {
        #[arg(long)]
        strict: bool,
        pkg: Option<String>,
    },
    Exists {
        pkg: String,
    },
    Push {
        pkg: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        force_warn: bool,
    },
    Promote {
        #[arg(long)]
        user: String,
        #[arg(long)]
        pushed_repo: Option<String>,
        #[arg(long)]
        batch: String,
    },
    ClearRemoved,
}

fn resolve_manifest_path(base: &PathBuf, pkg: &str) -> PathBuf {
    let direct = base.join(format!("{pkg}.oyup"));
    if direct.exists() {
        return direct;
    }
    let nested = base.join("oyup").join(format!("{pkg}.oyup"));
    if nested.exists() {
        return nested;
    }
    direct
}

fn post_api(cfg: &AuthConfig, action: &str, body: serde_json::Value, force_warn: bool) -> Result<String> {
    let remote = cfg.remote.as_deref().unwrap_or(DEFAULT_REMOTE).trim_end_matches('/');
    let user = cfg.user.as_deref().unwrap_or("");
    let token = cfg.token.as_deref().unwrap_or("");
    if user.is_empty() || token.is_empty() {
        bail!("not logged in; run `pdt login --user <user> --token <token>` first");
    }

    let client = reqwest::blocking::Client::new();
    let mut req = client
        .post(format!("{remote}/api.php"))
        .query(&[("action", action)])
        .bearer_auth(token)
        .header("X-Pdt-User", user)
        .json(&body);

    if force_warn {
        req = req.header("X-Pdt-Force-Warn", "1");
    }

    let resp = req.send()?;
    let status = resp.status();
    let text = resp.text()?;
    if !status.is_success() {
        bail!("{action} failed ({status}): {text}");
    }
    Ok(text)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let base_dir = cli.path.unwrap_or_else(|| PathBuf::from("."));

    match cli.command {
        Commands::Login {
            user,
            token,
            remote,
            pushed_repo,
        } => {
            let mut cfg = load_auth_config().unwrap_or_default();
            cfg.user = Some(user);
            cfg.token = Some(token);
            if let Some(r) = remote {
                cfg.remote = Some(r);
            } else if cfg.remote.is_none() {
                cfg.remote = Some(DEFAULT_REMOTE.to_string());
            }
            if let Some(repo) = pushed_repo {
                cfg.pushed_repo = Some(repo);
            } else if cfg.pushed_repo.is_none() {
                cfg.pushed_repo = Some(DEFAULT_REPO.to_string());
            }
            save_auth_config(&cfg)?;
            println!("Saved auth config.");
        }
        Commands::New { pkg, source_repo } => {
            fs::create_dir_all(&base_dir)?;
            let out_path = base_dir.join(format!("{pkg}.oyup"));
            let content = scaffold_oyup(&pkg, &source_repo);
            fs::write(&out_path, content)?;
            println!("Wrote {}", out_path.display());
        }
        Commands::Lint { strict, pkg } => {
            let mut files = Vec::new();
            if let Some(name) = pkg {
                files.push(resolve_manifest_path(&base_dir, &name));
            } else {
                for entry in fs::read_dir(&base_dir).with_context(|| format!("reading {}", base_dir.display()))? {
                    let entry = entry?;
                    let path = entry.path();
                    if path.extension().and_then(|s| s.to_str()) == Some("oyup") {
                        files.push(path);
                    }
                }
            }

            let mut failed = false;
            for path in files {
                let content = fs::read_to_string(&path)
                    .with_context(|| format!("reading {}", path.display()))?;
                let issues = lint_oyup_content(&content);
                if issues.is_empty() {
                    println!("OK: {}", path.display());
                } else {
                    failed = true;
                    println!("WARN: {} -> {}", path.display(), issues.join("; "));
                }
            }

            if failed && strict {
                bail!("lint failed in --strict mode");
            }
        }
        Commands::Exists { pkg } => {
            let cfg = load_auth_config()?;
            let remote = cfg.remote.as_deref().unwrap_or(DEFAULT_REMOTE).trim_end_matches('/');
            let idx = reqwest::blocking::get(format!("{remote}/pkgindex.txt"))?
                .error_for_status()?
                .text()?;
            let found = idx.lines().any(|l| l.trim() == pkg);
            println!("{}", if found { "present" } else { "missing" });
        }
        Commands::Push {
            pkg,
            dry_run,
            force_warn,
        } => {
            let cfg = load_auth_config()?;
            let path = resolve_manifest_path(&base_dir, &pkg);
            let content = fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            let batch_id = SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_secs()
                .to_string();
            let payload = PushPayload {
                pushed_repo: cfg
                    .pushed_repo
                    .clone()
                    .unwrap_or_else(|| DEFAULT_REPO.to_string()),
                batch_id,
                items: vec![PushItem {
                    kind: "manifest".to_string(),
                    pkg,
                    sha256: Some(sha256_hex(&content)),
                    content: Some(content),
                }],
            };
            let json_body = serde_json::to_value(&payload)?;
            if dry_run {
                println!("{}", serde_json::to_string_pretty(&json_body)?);
                return Ok(());
            }
            let out = post_api(&cfg, "push", json_body, force_warn)?;
            println!("{out}");
        }
        Commands::Promote {
            user,
            pushed_repo,
            batch,
        } => {
            let cfg = load_auth_config()?;
            let repo = pushed_repo
                .or(cfg.pushed_repo.clone())
                .unwrap_or_else(|| DEFAULT_REPO.to_string());
            let out = post_api(
                &cfg,
                "promote",
                serde_json::json!({
                    "user": user,
                    "pushed_repo": repo,
                    "batch_id": batch
                }),
                false,
            )?;
            println!("{out}");
        }
        Commands::ClearRemoved => {
            let cfg = load_auth_config()?;
            let out = post_api(&cfg, "clear_removed", serde_json::json!({}), false)?;
            println!("{out}");
        }
    }

    Ok(())
}