use std::path::PathBuf;
use std::process::Command;

pub fn confirm(title: &str, message: &str) -> bool {
    Command::new("zenity")
        .args(["--question", "--title", title, "--text", message])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn error(title: &str, message: &str) {
    let _ = Command::new("zenity")
        .args(["--error", "--title", title, "--text", message])
        .status();
}

pub fn pick_oyup_file() -> Option<PathBuf> {
    let out = Command::new("zenity")
        .args([
            "--file-selection",
            "--title",
            "Select <pkg>.oyup manifest",
            "--file-filter=OYUP manifests (*.oyup) | *.oyup",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!path.is_empty()).then_some(PathBuf::from(path))
}