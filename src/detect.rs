use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use serde::Deserialize;
use tar::Archive;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTarget {
    Desktop,
    Ide,
}

impl AppTarget {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Desktop => "Antigravity Desktop",
            Self::Ide => "Antigravity IDE",
        }
    }

    pub fn desktop_name(self) -> &'static str {
        match self {
            Self::Desktop => "Antigravity",
            Self::Ide => "Antigravity IDE",
        }
    }

    pub fn install_dir_name(self) -> &'static str {
        match self {
            Self::Desktop => "antigravity",
            Self::Ide => "antigravity-ide",
        }
    }

    pub fn default_binary_name(self) -> &'static str {
        match self {
            Self::Desktop => "antigravity",
            Self::Ide => "antigravity-ide",
        }
    }

    pub fn desktop_id(self) -> &'static str {
        match self {
            Self::Desktop => "antigravity.desktop",
            Self::Ide => "antigravity-ide.desktop",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Desktop => "antigravity",
            Self::Ide => "antigravity-ide",
        }
    }

    pub fn wm_class(self) -> &'static str {
        match self {
            Self::Desktop => "Antigravity",
            Self::Ide => "Antigravity IDE",
        }
    }

    pub fn generic_name(self) -> &'static str {
        match self {
            Self::Desktop => "AI Desktop Application",
            Self::Ide => "AI Coding IDE",
        }
    }

    pub fn comment(self) -> &'static str {
        match self {
            Self::Desktop => "Antigravity Desktop Application by Google DeepMind",
            Self::Ide => "Antigravity Coding IDE by Google DeepMind",
        }
    }

    pub fn categories(self) -> &'static str {
        match self {
            Self::Desktop => "Development;Utility;Network;",
            Self::Ide => "Development;IDE;TextEditor;Utility;",
        }
    }
}

#[derive(Debug, Clone)]
pub struct XdgPaths {
    pub home: PathBuf,
    pub data_home: PathBuf,
    pub bin_dir: PathBuf,
    pub applications_dir: PathBuf,
    pub icons_dir: PathBuf,
    pub desktop_dir: PathBuf,
}

impl XdgPaths {
    pub fn from_env() -> Result<Self, String> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "HOME environment variable is not set".to_string())?;

        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));

        let bin_dir = home.join(".local/bin");
        let applications_dir = data_home.join("applications");
        let icons_dir = data_home.join("icons");
        let desktop_dir = std::env::var_os("XDG_DESKTOP_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("Desktop"));

        Ok(Self {
            home,
            data_home,
            bin_dir,
            applications_dir,
            icons_dir,
            desktop_dir,
        })
    }

    pub fn install_dir(&self, target: AppTarget) -> PathBuf {
        self.data_home.join(target.install_dir_name())
    }

    pub fn desktop_file(&self, target: AppTarget) -> PathBuf {
        self.applications_dir.join(target.desktop_id())
    }

    pub fn desktop_shortcut(&self, target: AppTarget) -> PathBuf {
        self.desktop_dir.join(target.desktop_id())
    }

    pub fn bin_symlink(&self, target: AppTarget) -> PathBuf {
        self.bin_dir.join(target.default_binary_name())
    }
}

#[derive(Debug, Clone)]
pub struct InstalledInfo {
    pub target: AppTarget,
    pub install_dir: PathBuf,
    pub installed: bool,
    pub version: Option<String>,
    pub has_desktop_entry: bool,
    pub has_icon: bool,
}

#[derive(Debug, Clone)]
pub struct RunningProcess {
    pub pid: u32,
    pub name: String,
    pub exe_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ArchivePreview {
    pub path: PathBuf,
    pub file_name: String,
    pub size_bytes: u64,
    pub suggested_target: AppTarget,
    pub detected_version: Option<String>,
    pub entry_count: usize,
}

#[derive(Deserialize)]
struct ProductJson {
    #[serde(rename = "ideVersion")]
    ide_version: Option<String>,
}

#[derive(Deserialize)]
struct PackageJson {
    version: Option<String>,
}

pub fn inspect_installed(paths: &XdgPaths, target: AppTarget) -> InstalledInfo {
    let install_dir = paths.install_dir(target);
    let expected_bin = install_dir.join(target.default_binary_name());
    let installed = expected_bin.is_file();
    let version = if installed {
        read_installed_version(&install_dir)
    } else {
        None
    };

    let has_desktop_entry = paths.desktop_file(target).is_file();
    let icon_name = target.icon_name();
    let has_icon = paths
        .icons_dir
        .join(format!("hicolor/512x512/apps/{icon_name}.png"))
        .is_file()
        || paths
            .icons_dir
            .join(format!("hicolor/scalable/apps/{icon_name}.svg"))
            .is_file()
        || paths.icons_dir.join(format!("{icon_name}.png")).is_file()
        || paths.icons_dir.join(format!("{icon_name}.svg")).is_file();

    InstalledInfo {
        target,
        install_dir,
        installed,
        version,
        has_desktop_entry,
        has_icon,
    }
}

pub fn read_installed_version(install_dir: &Path) -> Option<String> {
    // 1. Antigravity IDE: resources/app/product.json -> ideVersion
    let product_json = install_dir.join("resources/app/product.json");
    if let Ok(raw) = fs::read_to_string(&product_json) {
        if let Ok(parsed) = serde_json::from_str::<ProductJson>(&raw) {
            if let Some(v) = parsed.ide_version {
                if !v.trim().is_empty() {
                    return Some(v.trim().to_string());
                }
            }
        }
    }

    // 2. Antigravity Desktop: top-level `version` file
    let version_file = install_dir.join("version");
    if let Ok(raw) = fs::read_to_string(&version_file) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    // 3. Fallback: resources/app/package.json -> version
    let pkg_json = install_dir.join("resources/app/package.json");
    if let Ok(raw) = fs::read_to_string(&pkg_json) {
        if let Ok(parsed) = serde_json::from_str::<PackageJson>(&raw) {
            if let Some(v) = parsed.version {
                if !v.trim().is_empty() {
                    return Some(v.trim().to_string());
                }
            }
        }
    }

    None
}

/// Scans `/proc` for running Antigravity Desktop or Antigravity IDE processes.
pub fn find_running_antigravity(target: AppTarget, _paths: &XdgPaths) -> Vec<RunningProcess> {
    let mut results = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return results;
    };

    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == std::process::id() {
            continue;
        }

        let proc_dir = entry.path();
        let comm = fs::read_to_string(proc_dir.join("comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let exe_path = fs::read_link(proc_dir.join("exe")).ok();
        let exe_name = exe_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(|s| s.trim_end_matches(" (deleted)").to_lowercase())
            .unwrap_or_default();
        let comm_lower = comm.to_lowercase();

        let matches = match target {
            AppTarget::Desktop => {
                exe_name == "antigravity" || (exe_name.is_empty() && comm_lower == "antigravity")
            }
            AppTarget::Ide => {
                exe_name == "antigravity-ide"
                    || (exe_name.is_empty() && comm_lower == "antigravity-ide")
            }
        };

        if matches {
            results.push(RunningProcess {
                pid,
                name: if comm.is_empty() {
                    target.default_binary_name().to_string()
                } else {
                    comm
                },
                exe_path,
            });
        }
    }

    results
}

/// Inspects a `.tar.gz` archive to auto-detect whether it is Antigravity Desktop or IDE,
/// plus version and entry count.
pub fn inspect_archive(path: &Path) -> Result<ArchivePreview, String> {
    if !path.is_file() {
        return Err(format!("File not found: {}", path.display()));
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive.tar.gz")
        .to_string();

    let lower_name = file_name.to_lowercase();
    if !lower_name.ends_with(".tar.gz") && !lower_name.ends_with(".tgz") {
        return Err("Only .tar.gz or .tgz archives are supported".to_string());
    }

    let meta = fs::metadata(path).map_err(|e| format!("Failed to read file metadata: {e}"))?;
    let file = fs::File::open(path).map_err(|e| format!("Failed to open archive: {e}"))?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    let mut entry_count = 0usize;
    let mut detected_version: Option<String> = None;
    let mut saw_ide_marker = lower_name.contains("ide");
    let mut saw_desktop_asar = false;

    let entries = archive
        .entries()
        .map_err(|e| format!("Invalid .tar.gz archive: {e}"))?;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("Corrupt archive entry: {e}"))?;
        entry_count += 1;

        let entry_path = entry
            .path()
            .map_err(|e| format!("Invalid path in archive: {e}"))?
            .to_path_buf();
        let path_str = entry_path.to_string_lossy().to_lowercase();

        if path_str.ends_with("/antigravity-ide")
            || path_str == "antigravity-ide"
            || path_str.ends_with("/resources/app/product.json")
        {
            saw_ide_marker = true;
        }
        if path_str.ends_with("/resources/app.asar") || path_str == "resources/app.asar" {
            saw_desktop_asar = true;
        }

        // Read IDE version from resources/app/product.json
        if path_str.ends_with("/resources/app/product.json")
            || path_str == "resources/app/product.json"
        {
            if entry.size() > 0 && entry.size() < 262_144 {
                let mut buf = String::new();
                if entry.read_to_string(&mut buf).is_ok() {
                    if let Ok(parsed) = serde_json::from_str::<ProductJson>(&buf) {
                        if let Some(v) = parsed.ide_version {
                            if !v.trim().is_empty() {
                                detected_version = Some(v.trim().to_string());
                            }
                        }
                    }
                }
            }
        }

        // Read Desktop version from top-level `version` file
        if detected_version.is_none()
            && (path_str == "version" || path_str.ends_with("/version"))
            && !path_str.contains("/resources/")
            && entry.size() > 0
            && entry.size() < 128
        {
            let mut buf = String::new();
            if entry.read_to_string(&mut buf).is_ok() {
                let v = buf.trim();
                if !v.is_empty() {
                    detected_version = Some(v.to_string());
                }
            }
        }
    }

    if entry_count == 0 {
        return Err("Archive is empty".to_string());
    }

    let suggested_target = if saw_ide_marker && !saw_desktop_asar {
        AppTarget::Ide
    } else {
        AppTarget::Desktop
    };

    Ok(ArchivePreview {
        path: path.to_path_buf(),
        file_name,
        size_bytes: meta.len(),
        suggested_target,
        detected_version,
        entry_count,
    })
}
