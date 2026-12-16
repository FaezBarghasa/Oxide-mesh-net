#!/usr/bin/env bash
set -euo pipefail

REPO="${OXIDE_REPO:-FaezBarghasa/Oxide-mesh-net}"
VERSION="${OXIDE_VERSION:-latest}"
FROM_DIR=""
USER_INSTALL=0
UNINSTALL=0

usage() {
  cat <<'EOF'
Oxide-Mesh-Net Installer (Linux & macOS)

Usage:
  install.sh [options]

Options:
  --version <tag>    Release tag to download (default: latest)
  --from-dir <dir>   Install from local release directory (e.g. dist/v1.0.0)
  --user             Install to ~/.local/bin without root
  --uninstall        Remove installed binaries and service
  -h, --help         Show this help
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version) VERSION="$2"; shift 2 ;;
    --from-dir) FROM_DIR="$2"; shift 2 ;;
    --user) USER_INSTALL=1; shift ;;
    --uninstall) UNINSTALL=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage; exit 1 ;;
  esac
done

OS="$(uname -s)"
ARCH="$(uname -m)"
case "$OS" in
  Linux) OS_KEY="linux" ;;
  Darwin) OS_KEY="macos" ;;
  *) echo "Unsupported OS: $OS" >&2; exit 1 ;;
esac

case "$ARCH" in
  x86_64|amd64) ARCH_KEY="x86_64" ;;
  arm64|aarch64) ARCH_KEY="aarch64" ;;
  *) echo "Unsupported architecture: $ARCH" >&2; exit 1 ;;
esac

if [[ "$USER_INSTALL" -eq 1 ]]; then
  BIN_DIR="${HOME}/.local/bin"
  SUDO=""
else
  BIN_DIR="/usr/local/bin"
  if [[ "$(id -u)" -eq 0 ]]; then
    SUDO=""
  else
    SUDO="sudo"
  fi
fi

if [[ "$UNINSTALL" -eq 1 ]]; then
  echo "Uninstalling Oxide-Mesh-Net..."
  if [[ "$OS" == "Linux" && "$USER_INSTALL" -eq 0 ]] && command -v systemctl >/dev/null 2>&1; then
    $SUDO systemctl disable --now oxide-daemon 2>/dev/null || true
    $SUDO rm -f /etc/systemd/system/oxide-daemon.service
    $SUDO systemctl daemon-reload 2>/dev/null || true
  elif [[ "$OS" == "Darwin" ]]; then
    if [[ "$USER_INSTALL" -eq 1 ]]; then
      launchctl unload "${HOME}/Library/LaunchAgents/net.oxidemesh.daemon.plist" 2>/dev/null || true
      rm -f "${HOME}/Library/LaunchAgents/net.oxidemesh.daemon.plist"
    else
      $SUDO launchctl unload /Library/LaunchDaemons/net.oxidemesh.daemon.plist 2>/dev/null || true
      $SUDO rm -f /Library/LaunchDaemons/net.oxidemesh.daemon.plist
    fi
  fi
  $SUDO rm -f "${BIN_DIR}/oxide-daemon" "${BIN_DIR}/oxide"
  echo "Oxide-Mesh-Net removed."
  exit 0
fi

TMP_DIR=""
cleanup() {
  if [[ -n "$TMP_DIR" && -d "$TMP_DIR" ]]; then
    rm -rf "$TMP_DIR"
  fi
}
trap cleanup EXIT

if [[ -z "$FROM_DIR" && -d "dist/v1.0.0" && -f "dist/v1.0.0/oxide-daemon" ]]; then
  FROM_DIR="dist/v1.0.0"
fi

if [[ -n "$FROM_DIR" ]]; then
  SRC_DIR="$FROM_DIR"
  echo "Installing from local directory: $SRC_DIR"
else
  TMP_DIR="$(mktemp -d)"
  SRC_DIR="$TMP_DIR"
  if [[ "$VERSION" == "latest" ]]; then
    ASSET_URL="https://github.com/${REPO}/releases/latest/download/oxide-mesh-net-${OS_KEY}-${ARCH_KEY}.tar.gz"
  else
    ASSET_URL="https://github.com/${REPO}/releases/download/${VERSION}/oxide-mesh-net-${VERSION}-${OS_KEY}-${ARCH_KEY}.tar.gz"
  fi
  echo "Downloading ${ASSET_URL}..."
  curl -fsSL "$ASSET_URL" -o "${TMP_DIR}/release.tar.gz"
  tar -xzf "${TMP_DIR}/release.tar.gz" -C "$TMP_DIR"
fi

if [[ -f "${SRC_DIR}/SHA256SUMS" ]]; then
  echo "Verifying SHA256 checksums..."
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$SRC_DIR" && sha256sum -c --ignore-missing SHA256SUMS)
  elif command -v shasum >/dev/null 2>&1; then
    (cd "$SRC_DIR" && shasum -a 256 -c SHA256SUMS)
  fi
fi

$SUDO mkdir -p "$BIN_DIR"
$SUDO install -m 0755 "${SRC_DIR}/oxide-daemon" "${BIN_DIR}/oxide-daemon"
$SUDO install -m 0755 "${SRC_DIR}/oxide" "${BIN_DIR}/oxide"

if [[ "$OS" == "Linux" && "$USER_INSTALL" -eq 0 ]] && command -v systemctl >/dev/null 2>&1; then
  SERVICE_SRC="${SRC_DIR}/oxide-daemon.service"
  if [[ ! -f "$SERVICE_SRC" && -f "packaging/systemd/oxide-daemon.service" ]]; then
    SERVICE_SRC="packaging/systemd/oxide-daemon.service"
  fi
  if [[ -f "$SERVICE_SRC" ]]; then
    $SUDO install -m 0644 "$SERVICE_SRC" /etc/systemd/system/oxide-daemon.service
    $SUDO systemctl daemon-reload
    $SUDO systemctl enable --now oxide-daemon
    echo "systemd service 'oxide-daemon' enabled and started."
  fi
elif [[ "$OS" == "Darwin" ]]; then
  if [[ "$USER_INSTALL" -eq 1 ]]; then
    PLIST="${HOME}/Library/LaunchAgents/net.oxidemesh.daemon.plist"
    mkdir -p "${HOME}/Library/LaunchAgents"
  else
    PLIST="/Library/LaunchDaemons/net.oxidemesh.daemon.plist"
  fi
  $SUDO tee "$PLIST" >/dev/null <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>net.oxidemesh.daemon</string>
  <key>ProgramArguments</key><array><string>${BIN_DIR}/oxide-daemon</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
</dict>
</plist>
EOF
  $SUDO launchctl load -w "$PLIST" 2>/dev/null || true
  echo "macOS launchd service configured at $PLIST."
fi

echo "Installed oxide and oxide-daemon to ${BIN_DIR}."
echo "Run 'oxide status' or 'oxide up' to get started."
