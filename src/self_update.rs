use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use serde::Deserialize;
use tar::Archive;

pub const GITHUB_REPO: &str = "Ijon6k/agy-updater";

#[derive(Debug, Clone)]
pub enum UpdateCheck {
    UpToDate { current: String },
    Available {
        latest: String,
        download_url: String,
        release_url: String,
    },
    NoReleasesYet,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

pub fn check_latest_release() -> Result<UpdateCheck, String> {
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let output = Command::new("curl")
        .args([
            "-sS",
            "-w",
            "\n%{http_code}",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: agy-updater",
            &url,
        ])
        .output()
        .map_err(|e| format!("Failed to run curl: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Network error checking GitHub: {}", stderr.trim()));
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let (body, code_str) = raw
        .rsplit_once('\n')
        .ok_or_else(|| "Unexpected response from GitHub API".to_string())?;
    let status_code: u16 = code_str.trim().parse().unwrap_or(0);

    if status_code == 404 {
        return Ok(UpdateCheck::NoReleasesYet);
    }
    if status_code != 200 {
        return Err(format!("GitHub API returned HTTP {status_code}"));
    }

    let release: GitHubRelease = serde_json::from_str(body)
        .map_err(|e| format!("Failed to parse GitHub release JSON: {e}"))?;

    let current = env!("CARGO_PKG_VERSION").to_string();
    let latest = release.tag_name.trim().to_string();

    if !is_newer_version(&current, &latest) {
        return Ok(UpdateCheck::UpToDate { current });
    }

    let arch_suffix = match std::env::consts::ARCH {
        "x86_64" => "linux-x86_64.tar.gz",
        "aarch64" => "linux-aarch64.tar.gz",
        other => {
            return Err(format!(
                "Update {latest} is available, but no auto-update asset for arch '{other}'"
            ));
        }
    };

    let download_url = release
        .assets
        .into_iter()
        .find(|a| a.name.ends_with(arch_suffix))
        .map(|a| a.browser_download_url)
        .ok_or_else(|| {
            format!(
                "Update {latest} found, but missing {arch_suffix} asset in release"
            )
        })?;

    Ok(UpdateCheck::Available {
        latest,
        download_url,
        release_url: release.html_url,
    })
}

pub fn perform_self_update(download_url: &str) -> Result<PathBuf, String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve current executable path: {e}"))?;

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!("agy-updater-selfupdate-{stamp}"));
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("Failed to create temp dir: {e}"))?;

    let archive_path = tmp_dir.join("update.tar.gz");
    let status = Command::new("curl")
        .args(["-fsSL", "-H", "User-Agent: agy-updater", download_url, "-o"])
        .arg(&archive_path)
        .status()
        .map_err(|e| format!("Failed to download update: {e}"))?;

    if !status.success() {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err("Download failed".to_string());
    }

    let file = fs::File::open(&archive_path)
        .map_err(|e| format!("Failed to open downloaded archive: {e}"))?;
    let mut archive = Archive::new(GzDecoder::new(file));

    let mut extracted_bin: Option<Vec<u8>> = None;
    for entry_res in archive
        .entries()
        .map_err(|e| format!("Invalid update archive: {e}"))?
    {
        let mut entry = entry_res.map_err(|e| format!("Corrupt entry: {e}"))?;
        let path = entry.path().map_err(|e| format!("Bad entry path: {e}"))?;
        if path.file_name().and_then(|n| n.to_str()) == Some("agy-updater") {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| format!("Failed reading binary from archive: {e}"))?;
            extracted_bin = Some(buf);
            break;
        }
    }

    let _ = fs::remove_dir_all(&tmp_dir);

    let bin_bytes =
        extracted_bin.ok_or_else(|| "Archive did not contain agy-updater binary".to_string())?;
    if bin_bytes.len() < 4 || &bin_bytes[0..4] != b"\x7fELF" {
        return Err("Downloaded binary is not a valid Linux ELF executable".to_string());
    }

    let parent = current_exe
        .parent()
        .ok_or_else(|| "Invalid executable parent directory".to_string())?;
    let staged_exe = parent.join(format!(".agy-updater.new-{stamp}"));

    fs::write(&staged_exe, &bin_bytes).map_err(|e| {
        format!(
            "Failed to write updated binary to {} (check permissions): {e}",
            staged_exe.display()
        )
    })?;

    let mut perms = fs::metadata(&staged_exe)
        .map_err(|e| format!("Failed to read perms: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&staged_exe, perms)
        .map_err(|e| format!("Failed to chmod updated binary: {e}"))?;

    fs::rename(&staged_exe, &current_exe).map_err(|e| {
        let _ = fs::remove_file(&staged_exe);
        format!(
            "Failed to replace {} (if installed via .deb/.rpm, update via package manager): {e}",
            current_exe.display()
        )
    })?;

    Ok(current_exe)
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let parse = |s: &str| -> (u64, u64, u64) {
        let cleaned = s.trim().trim_start_matches('v').trim_start_matches('V');
        let core = cleaned.split('-').next().unwrap_or(cleaned);
        let mut parts = core.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    };
    parse(latest) > parse(current)
}
