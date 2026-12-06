mod ui;

use std::path::PathBuf;
use std::process::ExitCode;

use agy_updater::detect::{inspect_archive, AppTarget, XdgPaths};
use agy_updater::installer::{install_archive, InstallOptions};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "-v" || a == "--version") {
        println!("agy-updater {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    let mut cli_install = false;
    let mut desktop_shortcut = false;
    let mut explicit_target: Option<AppTarget> = None;
    let mut archive_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--install" => {
                cli_install = true;
            }
            "--desktop-shortcut" => {
                desktop_shortcut = true;
            }
            "--target" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Error: --target requires 'ide' or 'desktop'");
                    return ExitCode::FAILURE;
                }
                explicit_target = match args[i].as_str() {
                    "ide" => Some(AppTarget::Ide),
                    "desktop" => Some(AppTarget::Desktop),
                    other => {
                        eprintln!("Error: unknown target '{other}' (expected 'ide' or 'desktop')");
                        return ExitCode::FAILURE;
                    }
                };
            }
            arg if !arg.starts_with('-') && archive_path.is_none() => {
                archive_path = Some(PathBuf::from(arg));
            }
            other => {
                eprintln!("Unknown argument: {other}");
                print_help();
                return ExitCode::FAILURE;
            }
        }
        i += 1;
    }

    if cli_install {
        let Some(path) = archive_path else {
            eprintln!("Error: --install requires a path to a .tar.gz archive");
            return ExitCode::FAILURE;
        };
        return run_cli_install(path, explicit_target, desktop_shortcut);
    }

    if let Err(err) = ui::run_gui(archive_path) {
        eprintln!("Failed to start GUI: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn run_cli_install(
    archive_path: PathBuf,
    explicit_target: Option<AppTarget>,
    create_desktop_shortcut: bool,
) -> ExitCode {
    let paths = match XdgPaths::from_env() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let target = match explicit_target {
        Some(t) => t,
        None => match inspect_archive(&archive_path) {
            Ok(preview) => preview.suggested_target,
            Err(e) => {
                eprintln!("Error inspecting archive: {e}");
                return ExitCode::FAILURE;
            }
        },
    };

    let opts = InstallOptions {
        archive_path,
        target,
        create_desktop_shortcut,
        paths,
    };

    let mut last_msg = String::new();
    match install_archive(&opts, |_p, msg| {
        if msg != last_msg {
            println!("{msg}");
            last_msg = msg.to_string();
        }
    }) {
        Ok(res) => {
            println!(
                "Installed {} ({}) -> {}",
                res.target.display_name(),
                res.version.as_deref().unwrap_or("unknown"),
                res.install_dir.display()
            );
            println!("Desktop entry: {}", res.desktop_file.display());
            println!("Icon: {}", res.icon_path.display());
            if res.was_running {
                println!("Note: Antigravity was running; restart it to use the new version.");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Install failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!(
        "agy-updater {} - Native Antigravity IDE & Desktop updater\n\
         \n\
         USAGE:\n\
         \tagy-updater [ARCHIVE.tar.gz]\n\
         \tagy-updater --install <ARCHIVE.tar.gz> [--target ide|desktop] [--desktop-shortcut]\n\
         \n\
         OPTIONS:\n\
         \t--install             Install/update headlessly without opening GUI\n\
         \t--target <TARGET>     Target profile: ide or desktop (auto-detected if omitted)\n\
         \t--desktop-shortcut    Also create a shortcut in ~/Desktop\n\
         \t-h, --help            Show this help message\n\
         \t-v, --version         Show version",
        env!("CARGO_PKG_VERSION")
    );
}
