# Oxide-Mesh-Net Documentation Wiki

Welcome to the complete documentation wiki for **Oxide-Mesh-Net (`v1.0.0`)** — a pure-Rust, zero-trust, post-quantum-ready QUIC mesh network with anti-DPI transport and a Dioxus control cockpit.

## Wiki Index

| Guide | Audience | Contents |
| :--- | :--- | :--- |
| [Installation & Packaging](installation.md) | Operators & End Users | Linux (`systemd`), macOS (`launchd`), Windows (`install.ps1`), rootless mode, building from source, uninstalling |
| [User, CLI & UI Guide](user-guide.md) | Operators & End Users | `oxide` CLI reference (`up`, `ssh`, `drop`, `serve`, `funnel`, `acl`), `oxide-ui` dashboard, `Ctrl+K` command palette |
| [Architecture & Implementation](architecture.md) | Systems & Rust Engineers | Crate map, `Noise_IK` + `ML-KEM-768`, zero-alloc `PacketArena`/`ArcSwap` hot path, anti-DPI stack, QUIC bi-stream mux |
| [Debugging & Troubleshooting](debugging.md) | Operators & Developers | Logs, `control.token`, `netcheck`, MagicDNS `:5353`, rootless SOCKS5 `:1055`, `netns` & `ws_control_e2e` tests |
| [Security & Zero-Trust Model](security.md) | Security Reviewers | Identity keys, `AclEngine` packet & bi-stream enforcement, `0600` WS bearer auth, BLAKE3 integrity, `systemd` hardening |
