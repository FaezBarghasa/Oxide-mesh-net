# Installation & Packaging Guide

## 1. Quick Install (Prebuilt Release)

### Linux & macOS
```bash
# System-wide install (configures systemd on Linux or launchd on macOS)
./scripts/install.sh

# Rootless user install (~/.local/bin, no sudo)
./scripts/install.sh --user

# Install from local release directory
./scripts/install.sh --from-dir dist/v1.0.0
```

### Windows (PowerShell)
```powershell
# Current user install (%LOCALAPPDATA%\OxideMesh\bin + logon scheduled task)
.\scripts\install.ps1

# Install from local release directory
.\scripts\install.ps1 -FromDir dist\v1.0.0
```

Both installers verify `SHA256SUMS` before copying `oxide` and `oxide-daemon`.

---

## 2. Building From Source

### Prerequisites
- Rust `1.85+` (Edition 2024) with `wasm32-unknown-unknown` target (for browser UI)
- Linux desktop UI (`oxide-ui`) system libraries:
  ```bash
  sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev pkg-config iproute2
  ```
- Sibling repository `../mqtt-async-embedded` checked out next to `Oxide-mesh-net`.

### Build Release Binaries
```bash
./scripts/release_build.sh dist/v1.0.0
```
This stages `oxide-daemon`, `oxide`, `oxide-daemon.service`, and `SHA256SUMS` in `dist/v1.0.0/`.

---

## 3. Running `oxide-daemon`

### Rootless / Unprivileged Mode
If `/dev/net/tun` or `CAP_NET_ADMIN` is unavailable, `oxide-daemon` automatically falls back to `UserspaceNetstackServer` (SOCKS5 / HTTP CONNECT proxy on `127.0.0.1:1055`).

### Hardened `systemd` Service (Linux)
Installed automatically by `scripts/install.sh` to `/etc/systemd/system/oxide-daemon.service`:
- Grants only `CAP_NET_ADMIN` and `CAP_NET_BIND_SERVICE`
- Enables `NoNewPrivileges=true`, `ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`
- Creates `/run/oxide-mesh` via `RuntimeDirectory=oxide-mesh`

---

## 4. Uninstalling
```bash
# Linux / macOS
./scripts/install.sh --uninstall
./scripts/install.sh --user --uninstall
```
```powershell
# Windows
.\scripts\install.ps1 -Uninstall
```
