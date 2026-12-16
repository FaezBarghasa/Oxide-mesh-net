# Debugging & Troubleshooting Guide

## 1. Logging & Diagnostics
Set `RUST_LOG` before launching `oxide-daemon`:
```bash
RUST_LOG=info,oxide_daemon=debug,oxide_transport=debug oxide-daemon
```

Check daemon health from CLI:
```bash
oxide ping
oxide status
oxide netcheck
oxide routes
```

---

## 2. WebSocket Control Plane (`oxide-ui` <-> `oxide-daemon`)
- Default bind: `ws://127.0.0.1:9090/api/v1/ws/control`
- Token file: `$XDG_RUNTIME_DIR/oxide-mesh/control.token` (mode `0600`, fallback `/tmp/oxide-mesh-control.token`)
- Pass token to desktop UI:
  ```bash
  OXIDE_CONTROL_TOKEN="$(cat "${XDG_RUNTIME_DIR:-/tmp}/oxide-mesh/control.token")" cargo run -p oxide-ui
  ```
- For local automated Playwright/CI testing without auth:
  ```bash
  oxide-daemon --allow-insecure-local-ws
  ```
- **Symptom: UI stuck on `CONNECTING`**: Verify `oxide-daemon` is listening on `127.0.0.1:9090` and `OXIDE_CONTROL_TOKEN` matches `control.token`.

---

## 3. TUN, Rootless Netstack & MagicDNS
- **TUN permission error (`Operation not permitted`)**: Either grant `CAP_NET_ADMIN` (via `systemd` unit or `sudo`), or let `oxide-daemon` fall back automatically to `UserspaceNetstackServer` on `127.0.0.1:1055` (SOCKS5 / HTTP CONNECT).
- **MagicDNS port `:5353` conflict**: Check `ss -ulnp | grep 5353`. Queries can also be tested directly via `oxide-ui` -> Network Services -> MagicDNS Diagnostic Query Tester.

---

## 4. Verification & Test Suite Commands
```bash
# Formatting & strict zero-warning lints
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Browser WASM build check
cargo check -p oxide-ui --target wasm32-unknown-unknown --no-default-features --features web

# Full workspace tests (unit, SSR, postcard, ws_control_e2e, hot_path_zero_alloc, middlebox_chaos)
cargo test --workspace

# Two-namespace Linux veth E2E (requires root / CAP_NET_ADMIN)
OXIDE_RUN_NETNS=1 sudo -E cargo test -p oxide-daemon --test netns_e2e -- --nocapture
```
