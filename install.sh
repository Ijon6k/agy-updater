#!/usr/bin/env bash
set -euo pipefail

REPO="${AGY_UPDATER_REPO:-Ijon6k/agy-updater}"
INSTALL_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"
ICON_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"

arch="$(uname -m)"
case "$arch" in
  x86_64|amd64) ARCH="x86_64" ;;
  aarch64|arm64) ARCH="aarch64" ;;
  *)
    echo "Unsupported architecture: $arch" >&2
    exit 1
    ;;
esac

if ! command -v curl >/dev/null 2>&1; then
  echo "Error: curl is required" >&2
  exit 1
fi

echo "Fetching latest release info for ${REPO} (${ARCH})..."
API_URL="https://api.github.com/repos/${REPO}/releases/latest"
ASSET_URL="$(curl -fsSL "$API_URL" | grep -Eo "https://[^\"]+linux-${ARCH}\\.tar\\.gz" | head -n 1)"

if [ -z "$ASSET_URL" ]; then
  echo "Error: Could not find linux-${ARCH}.tar.gz in latest release of ${REPO}" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading ${ASSET_URL}..."
curl -fsSL "$ASSET_URL" -o "${TMP_DIR}/agy-updater.tar.gz"
tar -xzf "${TMP_DIR}/agy-updater.tar.gz" -C "$TMP_DIR"

PKG_DIR="$(find "$TMP_DIR" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
if [ -z "$PKG_DIR" ]; then
  echo "Error: Unexpected archive layout" >&2
  exit 1
fi

mkdir -p "$INSTALL_DIR" "$APP_DIR" "$ICON_DIR"
install -m 755 "${PKG_DIR}/agy-updater" "${INSTALL_DIR}/agy-updater"
install -m 644 "${PKG_DIR}/agy-updater.svg" "${ICON_DIR}/agy-updater.svg"
sed "s|^Exec=.*|Exec=${INSTALL_DIR}/agy-updater %f|" "${PKG_DIR}/agy-updater.desktop" > "${APP_DIR}/agy-updater.desktop"
chmod 755 "${APP_DIR}/agy-updater.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

echo "Installed agy-updater to ${INSTALL_DIR}/agy-updater"
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *) echo "Note: Add ${INSTALL_DIR} to your PATH to run 'agy-updater' from terminal." ;;
esac
