# FAQ & Tailscale Migration Guide

## 1. Tailscale -> Oxide Command Mapping

| Tailscale | Oxide-Mesh-Net | Notes |
| :--- | :--- | :--- |
| `tailscale up` | `oxide up` | Activates tunnel & registers MagicDNS |
| `tailscale down` | `oxide down` | Pauses overlay forwarding |
| `tailscale status` | `oxide status` / `oxide peers` | Shows node ID, MTU, PMTU, peers |
| `tailscale netcheck` | `oxide netcheck` | NAT type, STUN reflexive IP, relay status |
| `tailscale ping` | `oxide ping` | Daemon / path liveness check |
| `tailscale ssh <host> <cmd>` | `oxide ssh <node-id> <cmd>` | Runs over `/oxide/ssh/1` QUIC bi-stream |
| `tailscale file cp <file> <host>:` | `oxide drop <node-id> <file>` | BLAKE3-verified `/oxide/drop/1` transfer |
| `tailscale serve` | `oxide serve` / `oxide vhost` | Local reverse proxy (`127.0.0.1:8088`) |
| `tailscale funnel` | `oxide funnel` | Public HTTPS ingress registration |
| `--tun=userspace-networking` | Automatic fallback (no `CAP_NET_ADMIN`) | SOCKS5/HTTP CONNECT on `127.0.0.1:1055` |

---

## 2. Default Network Ports

| Port | Protocol | Component | Purpose |
| :--- | :--- | :--- | :--- |
| `51820` | UDP | `TransportEngine` | Primary PQ-QUIC (`Noise_IK` + `ML-KEM-768`) |
| `9090` | TCP (loopback) | `WsControlServer` | Authenticated `postcard` WebSocket for `oxide-ui` |
| `5353` | UDP (loopback) | `MagicDnsServer` | Local `.oxide` / `.mesh.oxide` A/AAAA DNS |
| `1055` | TCP (loopback) | `UserspaceNetstackServer` | Rootless SOCKS5 & HTTP CONNECT proxy |
| `8088` | TCP (loopback) | `VirtualHostRouter` | Local reverse proxy for `oxide vhost` |
| `443` | TCP | `CdnBridge` / `TcpFallback` | Emergency WSS / TLS camouflage transport |

---

## 3. Frequently Asked Questions

### Why does `oxide-ui` show `CONNECTING` with empty peers by default?
Production builds (`AppState::disconnected()`) never fabricate fake peers or metrics. Start `oxide-daemon` and pass `OXIDE_CONTROL_TOKEN`, or run `cargo run -p oxide-ui --features demo-mock` for an offline UI preview.

### Why does MagicDNS bind `127.0.0.1:5353` instead of `:53`?
Binding `:53` conflicts with `systemd-resolved` and requires elevated privileges. Using `:5353` allows rootless operation while `DnsWatchdog` / `resolvectl` routes `.oxide` queries cleanly.

### How does `oxide-daemon` handle blocked UDP networks?
`TransportCircuitBreaker` monitors UDP path health and fails over automatically to port hopping or RFC 6455 WSS over TLS (`443`) via `CdnBridge` / `TcpFallback`.
