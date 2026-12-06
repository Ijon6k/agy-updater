use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use serde_json::Value;
use tar::Archive;

use crate::detect::{find_running_antigravity, read_installed_version, AppTarget, XdgPaths};

const FALLBACK_ICON_SVG: &[u8] = include_bytes!("../assets/antigravity.svg");

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub archive_path: PathBuf,
    pub target: AppTarget,
    pub create_desktop_shortcut: bool,
    pub paths: XdgPaths,
}

#[derive(Debug, Clone)]
pub struct InstallResult {
    pub target: AppTarget,
    pub version: Option<String>,
    pub install_dir: PathBuf,
    pub binary_path: PathBuf,
    pub symlink_path: PathBuf,
    pub desktop_file: PathBuf,
    pub desktop_shortcut: Option<PathBuf>,
    pub icon_path: PathBuf,
    pub replaced_previous: bool,
    pub was_running: bool,
}

pub fn install_archive<F>(opts: &InstallOptions, mut on_progress: F) -> Result<InstallResult, String>
where
    F: FnMut(f32, &str),
{
    if !opts.archive_path.is_file() {
        return Err(format!(
            "Archive does not exist: {}",
            opts.archive_path.display()
        ));
    }

    fs::create_dir_all(&opts.paths.data_home)
        .map_err(|e| format!("Failed to create {}: {e}", opts.paths.data_home.display()))?;

    let was_running = !find_running_antigravity(opts.target, &opts.paths).is_empty();

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);

    let staging_dir = opts.paths.data_home.join(format!(".agy-staging-{stamp}"));
    let backup_dir = opts.paths.data_home.join(format!(".agy-backup-{stamp}"));

    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)
        .map_err(|e| format!("Failed to create staging dir: {e}"))?;

    let result = run_staged_install(opts, &staging_dir, &backup_dir, was_running, &mut on_progress);

    if result.is_err() && staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }

    result
}

fn run_staged_install<F>(
    opts: &InstallOptions,
    staging_dir: &Path,
    backup_dir: &Path,
    was_running: bool,
    on_progress: &mut F,
) -> Result<InstallResult, String>
where
    F: FnMut(f32, &str),
{
    on_progress(0.05, "Opening .tar.gz archive...");
    extract_tar_gz(&opts.archive_path, staging_dir, on_progress)?;

    on_progress(0.72, "Preparing extracted files...");
    let app_root = unwrap_single_root(staging_dir)?;
    if app_root != staging_dir {
        move_dir_contents(&app_root, staging_dir)?;
        let _ = fs::remove_dir_all(&app_root);
    }

    let binary_rel = find_main_binary(staging_dir, opts.target)?;
    ensure_executables(staging_dir, &binary_rel)?;
    let version = read_installed_version(staging_dir);

    on_progress(0.82, "Replacing installation atomically...");
    let install_dir = opts.paths.install_dir(opts.target);
    let replaced_previous = atomic_swap_dir(staging_dir, &install_dir, backup_dir)?;

    on_progress(0.90, "Updating binary symlink & official icon...");
    let binary_path = install_dir.join(&binary_rel);
    let symlink_path = opts.paths.bin_symlink(opts.target);
    update_symlink(&binary_path, &symlink_path)?;

    let icon_path = install_icon(&install_dir, &opts.paths, opts.target)?;

    on_progress(0.95, "Writing desktop entry...");
    let desktop_file = write_desktop_entry(
        &opts.paths,
        opts.target,
        &binary_path,
        opts.create_desktop_shortcut,
    )?;

    let desktop_shortcut = if opts.create_desktop_shortcut && opts.paths.desktop_dir.is_dir() {
        Some(opts.paths.desktop_shortcut(opts.target))
    } else {
        None
    };

    refresh_desktop_caches(&opts.paths);

    on_progress(1.0, "Complete");

    Ok(InstallResult {
        target: opts.target,
        version,
        install_dir,
        binary_path,
        symlink_path,
        desktop_file,
        desktop_shortcut,
        icon_path,
        replaced_previous,
        was_running,
    })
}

fn extract_tar_gz<F>(archive_path: &Path, dest: &Path, on_progress: &mut F) -> Result<(), String>
where
    F: FnMut(f32, &str),
{
    let total_bytes = fs::metadata(archive_path)
        .map(|m| m.len().max(1))
        .unwrap_or(1);

    let file =
        fs::File::open(archive_path).map_err(|e| format!("Failed to open archive: {e}"))?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);
    archive.set_preserve_permissions(true);

    let entries = archive
        .entries()
        .map_err(|e| format!("Failed to read tar entries: {e}"))?;

    let mut extracted = 0usize;
    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("Corrupt tar entry: {e}"))?;
        let rel_path = sanitize_rel_path(
            &entry
                .path()
                .map_err(|e| format!("Invalid tar entry path: {e}"))?,
        )?;

        if rel_path.as_os_str().is_empty() {
            continue;
        }

        let out_path = dest.join(&rel_path);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
        }

        entry
            .unpack(&out_path)
            .map_err(|e| format!("Failed to extract {}: {e}", rel_path.display()))?;

        extracted += 1;
        if extracted % 150 == 0 {
            let pos = entry.raw_file_position().min(total_bytes);
            let ratio = ((pos as f32) / ((total_bytes as f32) * 2.5)).clamp(0.02, 0.98);
            on_progress(
                0.08 + ratio * 0.62,
                &format!("Extracting files ({extracted})..."),
            );
        }
    }

    if extracted == 0 {
        return Err("Archive contained no extractable files".to_string());
    }

    Ok(())
}

fn sanitize_rel_path(path: &Path) -> Result<PathBuf, String> {
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(p) => clean.push(p),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Unsafe path in archive: {}", path.display()));
            }
        }
    }
    Ok(clean)
}

fn unwrap_single_root(staging_dir: &Path) -> Result<PathBuf, String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(staging_dir)
        .map_err(|e| format!("Failed to read staging dir: {e}"))?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .collect();

    if entries.len() == 1 && entries[0].is_dir() {
        return Ok(entries.remove(0));
    }

    Ok(staging_dir.to_path_buf())
}

fn move_dir_contents(src: &Path, dst: &Path) -> Result<(), String> {
    for entry in fs::read_dir(src).map_err(|e| format!("Failed to read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("Dir entry error: {e}"))?;
        let from = entry.path();
        let Some(name) = from.file_name() else {
            continue;
        };
        let to = dst.join(name);
        fs::rename(&from, &to)
            .map_err(|e| format!("Failed to move {}: {e}", from.display()))?;
    }
    Ok(())
}

fn find_main_binary(app_dir: &Path, target: AppTarget) -> Result<PathBuf, String> {
    let candidates = match target {
        AppTarget::Desktop => vec!["antigravity", "Antigravity"],
        AppTarget::Ide => vec!["antigravity-ide", "Antigravity IDE", "antigravity"],
    };

    for name in &candidates {
        let p = app_dir.join(name);
        if p.is_file() {
            return Ok(PathBuf::from(name));
        }
    }
    for name in &candidates {
        let bin_p = app_dir.join("bin").join(name);
        if bin_p.is_file() {
            return Ok(PathBuf::from("bin").join(name));
        }
    }

    let mut best: Option<(u64, PathBuf)> = None;
    for entry in fs::read_dir(app_dir).map_err(|e| format!("Failed to scan app dir: {e}"))? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if matches!(ext, "pak" | "dat" | "bin" | "json" | "txt" | "html" | "so" | "so.1") {
            continue;
        }
        if is_elf_file(&path) {
            let rel = path.strip_prefix(app_dir).unwrap_or(&path).to_path_buf();
            if best.as_ref().is_none_or(|(sz, _)| meta.len() > *sz) {
                best = Some((meta.len(), rel));
            }
        }
    }

    best.map(|(_, p)| p)
        .ok_or_else(|| "Could not find Antigravity executable inside archive".to_string())
}

fn is_elf_file(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).is_ok() && magic == [0x7f, b'E', b'L', b'F']
}

fn ensure_executables(app_dir: &Path, main_rel: &Path) -> Result<(), String> {
    let main_path = app_dir.join(main_rel);
    set_exec_mode(&main_path)?;

    for helper in [
        "chrome-sandbox",
        "chrome_crashpad_handler",
        "bin/antigravity-ide",
        "bin/antigravity",
    ] {
        let p = app_dir.join(helper);
        if p.is_file() {
            set_exec_mode(&p)?;
        }
    }
    Ok(())
}

fn set_exec_mode(path: &Path) -> Result<(), String> {
    let mut perms = fs::metadata(path)
        .map_err(|e| format!("Failed to read permissions for {}: {e}", path.display()))?
        .permissions();
    let mode = perms.mode();
    perms.set_mode(mode | 0o755);
    fs::set_permissions(path, perms)
        .map_err(|e| format!("Failed to chmod {}: {e}", path.display()))
}

fn atomic_swap_dir(
    staging_dir: &Path,
    install_dir: &Path,
    backup_dir: &Path,
) -> Result<bool, String> {
    let had_existing = install_dir.exists();
    if had_existing {
        fs::rename(install_dir, backup_dir).map_err(|e| {
            format!(
                "Failed to move existing installation {} to backup: {e}",
                install_dir.display()
            )
        })?;
    }

    if let Err(e) = fs::rename(staging_dir, install_dir) {
        if had_existing && backup_dir.exists() {
            let _ = fs::rename(backup_dir, install_dir);
        }
        return Err(format!(
            "Failed to move new installation into {}: {e}",
            install_dir.display()
        ));
    }

    if had_existing && backup_dir.exists() {
        let _ = fs::remove_dir_all(backup_dir);
    }

    Ok(had_existing)
}

fn update_symlink(target_bin: &Path, link_path: &Path) -> Result<(), String> {
    if let Some(parent) = link_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }

    let tmp_link = link_path.with_extension("tmp-link");
    if tmp_link.exists() || fs::symlink_metadata(&tmp_link).is_ok() {
        let _ = fs::remove_file(&tmp_link);
    }
    symlink(target_bin, &tmp_link)
        .map_err(|e| format!("Failed to create symlink {}: {e}", tmp_link.display()))?;
    fs::rename(&tmp_link, link_path)
        .map_err(|e| format!("Failed to activate symlink {}: {e}", link_path.display()))?;

    Ok(())
}

/// Installs the official icon from the extracted Antigravity package:
/// - Antigravity Desktop: extracts `icon.png` directly from `resources/app.asar`
/// - Antigravity IDE: uses `resources/app/resources/linux/code.png` (or official top-level icon)
/// Never grabs random extension icons.
fn install_icon(app_dir: &Path, paths: &XdgPaths, target: AppTarget) -> Result<PathBuf, String> {
    let icon_name = target.icon_name();
    let png_dest = paths
        .icons_dir
        .join(format!("hicolor/512x512/apps/{icon_name}.png"));
    let svg_dest = paths
        .icons_dir
        .join(format!("hicolor/scalable/apps/{icon_name}.svg"));

    // 1. Check exact official loose icon paths inside the extracted package
    let official_candidates = [
        "resources/app/resources/linux/code.png",
        "resources/app/resources/linux/antigravity-ide.png",
        "resources/app/resources/linux/antigravity.png",
        "resources/antigravity.png",
        "antigravity-ide.png",
        "antigravity.png",
        "icon.png",
    ];

    for rel in official_candidates {
        let p = app_dir.join(rel);
        if p.is_file() {
            if let Some(parent) = png_dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create icon dir: {e}"))?;
            }
            fs::copy(&p, &png_dest).map_err(|e| format!("Failed to copy icon: {e}"))?;
            let _ = fs::copy(&p, paths.icons_dir.join(format!("{icon_name}.png")));
            return Ok(png_dest);
        }
    }

    // 2. Extract official `icon.png` from Electron `resources/app.asar` (Antigravity Desktop)
    let asar_path = app_dir.join("resources/app.asar");
    if asar_path.is_file() {
        if let Some(png_bytes) = extract_file_from_asar(&asar_path, "icon.png") {
            if let Some(parent) = png_dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create icon dir: {e}"))?;
            }
            fs::write(&png_dest, &png_bytes)
                .map_err(|e| format!("Failed to write extracted ASAR icon: {e}"))?;
            let _ = fs::write(paths.icons_dir.join(format!("{icon_name}.png")), &png_bytes);
            return Ok(png_dest);
        }
    }

    // 3. Preserve existing user-installed icon if already present
    if png_dest.is_file() {
        return Ok(png_dest);
    }

    // 4. Last-resort fallback SVG icon
    if let Some(parent) = svg_dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create icon dir: {e}"))?;
    }
    fs::write(&svg_dest, FALLBACK_ICON_SVG)
        .map_err(|e| format!("Failed to write fallback icon: {e}"))?;
    let _ = fs::write(
        paths.icons_dir.join(format!("{icon_name}.svg")),
        FALLBACK_ICON_SVG,
    );

    Ok(svg_dest)
}

/// Pure-Rust minimal Electron ASAR reader to extract a top-level file (e.g., `icon.png`).
pub fn extract_file_from_asar(asar_path: &Path, file_name: &str) -> Option<Vec<u8>> {
    let mut file = fs::File::open(asar_path).ok()?;
    let mut prefix = [0u8; 16];
    file.read_exact(&mut prefix).ok()?;

    let hdr_payload_size = u32::from_le_bytes(prefix[4..8].try_into().ok()?) as u64;
    let str_len = u32::from_le_bytes(prefix[12..16].try_into().ok()?) as usize;
    if str_len == 0 || str_len > 32 * 1024 * 1024 {
        return None;
    }

    let mut hdr_buf = vec![0u8; str_len];
    file.read_exact(&mut hdr_buf).ok()?;
    let hdr_json: Value = serde_json::from_slice(&hdr_buf).ok()?;

    let entry = hdr_json.get("files")?.get(file_name)?;
    let size = entry.get("size")?.as_u64()? as usize;
    let offset_str = entry.get("offset")?.as_str()?;
    let offset: u64 = offset_str.parse().ok()?;

    if size == 0 || size > 16 * 1024 * 1024 {
        return None;
    }

    let data_base = 8u64.checked_add(hdr_payload_size)?;
    let abs_offset = data_base.checked_add(offset)?;
    file.seek(SeekFrom::Start(abs_offset)).ok()?;

    let mut out = vec![0u8; size];
    file.read_exact(&mut out).ok()?;
    Some(out)
}

fn write_desktop_entry(
    paths: &XdgPaths,
    target: AppTarget,
    binary_path: &Path,
    create_shortcut: bool,
) -> Result<PathBuf, String> {
    fs::create_dir_all(&paths.applications_dir)
        .map_err(|e| format!("Failed to create applications dir: {e}"))?;

    let bin = binary_path.display();
    let content = format!(
        "[Desktop Entry]\n\
         Version=1.0\n\
         Type=Application\n\
         Name={name}\n\
         GenericName={generic}\n\
         Comment={comment}\n\
         Exec={bin} %F\n\
         Icon={icon}\n\
         Terminal=false\n\
         StartupNotify=true\n\
         StartupWMClass={wm_class}\n\
         Categories={categories}\n\
         MimeType=text/plain;inode/directory;application/x-zerosize;\n\
         Keywords=antigravity;ide;code;editor;ai;google;\n\
         Actions=NewWindow;\n\
         \n\
         [Desktop Action NewWindow]\n\
         Name=New Window\n\
         Exec={bin} --new-window %F\n\
         Icon={icon}\n",
        name = target.desktop_name(),
        generic = target.generic_name(),
        comment = target.comment(),
        icon = target.icon_name(),
        wm_class = target.wm_class(),
        categories = target.categories(),
    );

    let desktop_file = paths.desktop_file(target);
    fs::write(&desktop_file, &content)
        .map_err(|e| format!("Failed to write {}: {e}", desktop_file.display()))?;
    set_exec_mode(&desktop_file)?;

    if create_shortcut && paths.desktop_dir.is_dir() {
        let shortcut = paths.desktop_shortcut(target);
        fs::write(&shortcut, &content)
            .map_err(|e| format!("Failed to write {}: {e}", shortcut.display()))?;
        set_exec_mode(&shortcut)?;
    }

    Ok(desktop_file)
}

fn refresh_desktop_caches(paths: &XdgPaths) {
    let hicolor = paths.icons_dir.join("hicolor");
    let _ = Command::new("gtk-update-icon-cache")
        .arg("-f")
        .arg("-t")
        .arg(&hicolor)
        .output();
    let _ = Command::new("update-desktop-database")
        .arg(&paths.applications_dir)
        .output();
}
