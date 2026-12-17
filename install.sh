#!/usr/bin/env bash
set -euo pipefail

REPO="xengoski/clipforge"
BIN_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"
ICON_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"

install_assets() {
  if [[ -f "${SCRIPT_DIR}/assets/io.clipforge.App.svg" ]]; then
    cp "${SCRIPT_DIR}/assets/io.clipforge.App.svg" "${ICON_DIR}/io.clipforge.App.svg"
  else
    curl -fsSL "https://raw.githubusercontent.com/${REPO}/main/assets/io.clipforge.App.svg" \
      -o "${ICON_DIR}/io.clipforge.App.svg"
  fi

  cat > "${APP_DIR}/io.clipforge.App.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=ClipForge
GenericName=Edit Clip Search Engine
Comment=Ultra-light universal edit-clip search engine, zero-download libmpv previewer & byte-range trimmer
Exec=${BIN_DIR}/clipforge
Icon=io.clipforge.App
Terminal=false
Categories=AudioVideo;Video;AudioVideoEditing;
Keywords=clips;twixtor;scenepack;edit;video;sakuga;
StartupWMClass=io.clipforge.App
EOF

  chmod +x "${BIN_DIR}/clipforge"
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" 2>/dev/null || true
  command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "${HOME}/.local/share/icons/hicolor" 2>/dev/null || true
}

if [[ "${1:-}" != "--from-source" && -f "${SCRIPT_DIR}/target/release/clipforge" ]]; then
  echo "Installing local release binary..."
  install -m 755 "${SCRIPT_DIR}/target/release/clipforge" "${BIN_DIR}/clipforge"
elif [[ "${1:-}" != "--from-source" && "$(uname -m)" == "x86_64" ]]; then
  echo "Downloading latest ClipForge release for Linux x86_64..."
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT
  if curl -fsSL "https://github.com/${REPO}/releases/latest/download/clipforge-linux-x86_64.tar.gz" \
      -o "${TMP_DIR}/clipforge.tar.gz"; then
    tar -xzf "${TMP_DIR}/clipforge.tar.gz" -C "$TMP_DIR"
    install -m 755 "${TMP_DIR}/clipforge" "${BIN_DIR}/clipforge"
  else
    echo "Release download unavailable; building from source..."
    git clone --depth 1 "https://github.com/${REPO}.git" "${TMP_DIR}/src"
    (cd "${TMP_DIR}/src" && cargo build --release)
    install -m 755 "${TMP_DIR}/src/target/release/clipforge" "${BIN_DIR}/clipforge"
  fi
else
  echo "Building ClipForge from source..."
  (cd "$SCRIPT_DIR" && cargo build --release)
  install -m 755 "${SCRIPT_DIR}/target/release/clipforge" "${BIN_DIR}/clipforge"
fi

install_assets
echo "Installed ClipForge -> ${BIN_DIR}/clipforge"
echo "Desktop launcher   -> ${APP_DIR}/io.clipforge.App.desktop"
