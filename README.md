# agy-updater

Desktop installer and updater for Antigravity Desktop and Antigravity IDE on Linux.

Drop a `.tar.gz` archive to install or replace an existing installation, with automatic icon, symlink, and desktop entry setup.

<p align="center">
  <img src="assets/preview.jpg" alt="agy-updater preview" width="460" />
</p>

## Install

### Quick Install (curl)

```sh
curl -fsSL https://raw.githubusercontent.com/Ijon6k/agy-updater/main/install.sh | bash
```

### Packages ([Releases](https://github.com/Ijon6k/agy-updater/releases/latest))

- **AppImage** (any Linux distro, `x86_64` / `aarch64`):
  Download `agy-updater-<version>-<arch>.AppImage`, make it executable, and run it.
- **Debian / Ubuntu / Mint** (`.deb`):
  Double-click to install or run `sudo apt install ./agy-updater_<version>_<arch>.deb`.
- **Fedora / RHEL / openSUSE** (`.rpm`):
  Double-click to install or run `sudo dnf install ./agy-updater-<version>.<arch>.rpm`.
- **Portable Archive** (`.tar.gz`):
  Extract and run `./install.sh` or `./agy-updater`.

## Features

- **Fresh install & update**: works whether Antigravity is not installed yet or already installed
- **Atomic replacement**: stages extraction on the same filesystem and swaps directories, so updating works even while Antigravity is running
- **Drag and drop**: drop `.tar.gz` / `.tgz` files directly onto the window (with native file picker fallback)
- **Automatic desktop integration**: sets executable permissions, installs `~/.local/bin` symlink, updates hicolor icons, and writes `.desktop` entries (with optional `~/Desktop` shortcut)
- **Native UI**: built with Rust and `iced` (`tiny-skia` software renderer, no browser wrapper or GPU driver requirement)

## Usage

GUI mode:

```sh
agy-updater
```

Or open an archive directly:

```sh
agy-updater /path/to/Antigravity.tar.gz
```

Headless CLI mode:

```sh
agy-updater --install /path/to/Antigravity.tar.gz
agy-updater --install /path/to/Antigravity.tar.gz --target ide --desktop-shortcut
```

## Build with Container

No host Rust toolchain required (uses Podman or Docker):

```sh
podman build -t agy-updater-builder -f Containerfile .
podman run --rm -v "$PWD:/workspace:Z" agy-updater-builder cargo test
podman run --rm -v "$PWD:/workspace:Z" agy-updater-builder cargo build --release
```

The compiled binary is output to `target/release/agy-updater`.
