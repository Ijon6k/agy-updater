use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::write::GzEncoder;
use flate2::Compression;
use tar::Builder;

use agy_updater::detect::{inspect_archive, inspect_installed, AppTarget, XdgPaths};
use agy_updater::installer::{install_archive, InstallOptions};
use agy_updater::self_update::is_newer_version;

struct TempTestDir(PathBuf);

impl TempTestDir {
    fn new(name: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("agy-updater-test-{name}-{stamp}"));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_xdg(root: &Path) -> XdgPaths {
    let home = root.join("home");
    let data_home = home.join(".local/share");
    let desktop_dir = home.join("Desktop");
    fs::create_dir_all(&desktop_dir).unwrap();
    XdgPaths {
        bin_dir: home.join(".local/bin"),
        applications_dir: data_home.join("applications"),
        icons_dir: data_home.join("icons"),
        desktop_dir,
        data_home,
        home,
    }
}

fn build_tar_gz(dest: &Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(dest).unwrap();
    let enc = GzEncoder::new(file, Compression::fast());
    let mut tar = Builder::new(enc);
    for (name, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, name, *data).unwrap();
    }
    tar.finish().unwrap();
}

/// Builds a minimal valid Electron ASAR blob containing `icon.png`.
fn build_minimal_asar(icon_bytes: &[u8]) -> Vec<u8> {
    let header_json = format!(
        r#"{{"files":{{"icon.png":{{"size":{},"offset":"0"}}}}}}"#,
        icon_bytes.len()
    );
    let str_bytes = header_json.as_bytes();
    let padded_str_len = (str_bytes.len() + 3) & !3;
    let str_pickle_size = (4 + padded_str_len) as u32;
    let hdr_payload_size = 4 + str_pickle_size;

    let mut out = Vec::new();
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&hdr_payload_size.to_le_bytes());
    out.extend_from_slice(&str_pickle_size.to_le_bytes());
    out.extend_from_slice(&(str_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(str_bytes);
    out.resize(16 + padded_str_len, 0);
    out.extend_from_slice(icon_bytes);
    out
}

#[test]
fn desktop_install_extracts_asar_icon_and_replaces_atomically() {
    let tmp = TempTestDir::new("desktop");
    let paths = make_xdg(tmp.path());

    let official_icon = b"\x89PNG\r\n\x1a\nOFFICIAL_DESKTOP_ICON";
    let asar_bytes = build_minimal_asar(official_icon);

    let v1_archive = tmp.path().join("Antigravity.tar.gz");
    build_tar_gz(
        &v1_archive,
        &[
            ("Antigravity-x64/antigravity", b"\x7fELFdesktop-v1"),
            ("Antigravity-x64/chrome-sandbox", b"\x7fELFsandbox"),
            ("Antigravity-x64/version", b"44.9.1\n"),
            ("Antigravity-x64/resources/app.asar", &asar_bytes),
        ],
    );

    let preview = inspect_archive(&v1_archive).expect("inspect desktop");
    assert_eq!(preview.suggested_target, AppTarget::Desktop);
    assert_eq!(preview.detected_version.as_deref(), Some("44.9.1"));

    let res1 = install_archive(
        &InstallOptions {
            archive_path: v1_archive,
            target: AppTarget::Desktop,
            create_desktop_shortcut: true,
            paths: paths.clone(),
        },
        |_, _| {},
    )
    .expect("install desktop v1");

    assert!(!res1.replaced_previous);
    assert_eq!(res1.version.as_deref(), Some("44.9.1"));
    assert!(res1.icon_path.ends_with("antigravity.png"));
    assert_eq!(fs::read(&res1.icon_path).unwrap(), official_icon);
    assert!(res1.desktop_file.ends_with("antigravity.desktop"));
    assert!(res1.desktop_shortcut.as_ref().unwrap().is_file());

    let stale = res1.install_dir.join("stale.txt");
    fs::write(&stale, b"old").unwrap();

    let v2_archive = tmp.path().join("Antigravity-v2.tar.gz");
    build_tar_gz(
        &v2_archive,
        &[
            ("Antigravity-x64/antigravity", b"\x7fELFdesktop-v2"),
            ("Antigravity-x64/version", b"45.0.0\n"),
            ("Antigravity-x64/resources/app.asar", &asar_bytes),
        ],
    );

    let res2 = install_archive(
        &InstallOptions {
            archive_path: v2_archive,
            target: AppTarget::Desktop,
            create_desktop_shortcut: false,
            paths: paths.clone(),
        },
        |_, _| {},
    )
    .expect("install desktop v2");

    assert!(res2.replaced_previous);
    assert_eq!(res2.version.as_deref(), Some("45.0.0"));
    assert!(!stale.exists());
    assert_eq!(fs::read(&res2.binary_path).unwrap(), b"\x7fELFdesktop-v2");
}

#[test]
fn ide_install_uses_official_code_png_and_ignores_extension_icons() {
    let tmp = TempTestDir::new("ide");
    let paths = make_xdg(tmp.path());

    let official_ide_icon = b"\x89PNG\r\n\x1a\nOFFICIAL_IDE_ICON";
    let huge_decoy_extension_icon = vec![0xAAu8; 64 * 1024];

    let archive = tmp.path().join("Antigravity IDE.tar.gz");
    build_tar_gz(
        &archive,
        &[
            ("Antigravity IDE/antigravity-ide", b"\x7fELFide-bin"),
            ("Antigravity IDE/bin/antigravity-ide", b"#!/bin/sh\n"),
            (
                "Antigravity IDE/resources/app/product.json",
                br#"{"nameShort":"Antigravity IDE","ideVersion":"2.9.0","applicationName":"antigravity-ide"}"#,
            ),
            (
                "Antigravity IDE/resources/app/resources/linux/code.png",
                official_ide_icon,
            ),
            (
                "Antigravity IDE/resources/app/extensions/random/icon.png",
                &huge_decoy_extension_icon,
            ),
        ],
    );

    let preview = inspect_archive(&archive).expect("inspect ide");
    assert_eq!(preview.suggested_target, AppTarget::Ide);
    assert_eq!(preview.detected_version.as_deref(), Some("2.9.0"));

    let res = install_archive(
        &InstallOptions {
            archive_path: archive,
            target: AppTarget::Ide,
            create_desktop_shortcut: false,
            paths: paths.clone(),
        },
        |_, _| {},
    )
    .expect("install ide");

    assert_eq!(res.version.as_deref(), Some("2.9.0"));
    assert!(res.desktop_file.ends_with("antigravity-ide.desktop"));
    assert!(res.icon_path.ends_with("antigravity-ide.png"));
    assert_eq!(
        fs::read(&res.icon_path).unwrap(),
        official_ide_icon,
        "must pick official code.png, never a random extension icon"
    );

    let mode = fs::metadata(&res.binary_path).unwrap().permissions().mode();
    assert_ne!(mode & 0o111, 0);

    let info = inspect_installed(&paths, AppTarget::Ide);
    assert!(info.installed);
    assert_eq!(info.version.as_deref(), Some("2.9.0"));
}

#[test]
fn rejects_non_tar_gz() {
    let tmp = TempTestDir::new("reject");
    let bad = tmp.path().join("not-an-archive.zip");
    fs::write(&bad, b"PK\x03\x04").unwrap();
    let err = inspect_archive(&bad).unwrap_err();
    assert!(err.contains(".tar.gz"));
}

#[test]
fn version_comparison_handles_short_tags() {
    assert!(!is_newer_version("0.1.0", "0.1"));
    assert!(!is_newer_version("0.1.0", "v0.1.0"));
    assert!(is_newer_version("0.1.0", "0.2"));
    assert!(is_newer_version("0.1.0", "v0.1.1"));
    assert!(is_newer_version("0.1.0", "1.0.0"));
}
