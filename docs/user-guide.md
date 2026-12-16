# User, CLI & UI Guide

## 1. CLI Reference (`oxide`)

| Command | Description | Example |
| :--- | :--- | :--- |
| `oxide up` | Activate tunnel, register MagicDNS & coordinator signaling | `oxide up` |
| `oxide down` | Pause tunnel packet forwarding | `oxide down` |
| `oxide status` | Show node ID, TUN MTU, active peers, PMTU, overlay IPs | `oxide status` |
| `oxide peers` | List connected mesh peers | `oxide peers` |
| `oxide routes` | Print active RCU radix routing table | `oxide routes` |
| `oxide ping <target>` | Ping daemon / check responsiveness | `oxide ping` |
| `oxide netcheck` | Inspect NAT type, STUN reflexive address, relay state | `oxide netcheck` |
| `oxide ssh <peer> [cmd...]` | Execute remote command over `/oxide/ssh/1` QUIC bi-stream | `oxide ssh <node-id> uname -a` |
| `oxide drop <peer> <file>` | Stream BLAKE3-verified file over `/oxide/drop/1` | `oxide drop <node-id> ./bundle.zst` |
| `oxide serve <port>` | Expose local TCP service to mesh | `oxide serve 8080` |
| `oxide funnel <port>` | Expose local service via public ingress funnel | `oxide funnel 8080` |
| `oxide vhost <domain> <port>` | Map MagicDNS HTTP virtual host to local port | `oxide vhost api.mesh.oxide 8080` |
| `oxide acl reload [--file]` | Hot-reload `AclEngine` policy without dropping connections | `oxide acl reload --file acl.json` |

---

## 2. `oxide-ui` Control Cockpit

`oxide-ui` connects to `oxide-daemon` over `ws://127.0.0.1:9090/api/v1/ws/control` using binary `postcard` framing.

- **Connecting State**: Without a running daemon, `oxide-ui` displays an honest `CONNECTING` / `RETRYING` banner and `Skeleton` placeholders (use `--features demo-mock` only for offline UI demos).
- **Command Palette (`Ctrl+K` / `Cmd+K`)**: Jump across all 7 views, toggle Emergency WSS fallback, clear exit nodes, or inspect any peer. (`Escape` closes the palette before closing the peer drawer.)
- **7 Views**:
  1. **Dashboard**: Compact status strip (tunnel toggle, 1-tap overlay IP copy, active exit node pill), dot-matrix Live Mesh Topology SVG, Link Telemetry card, Peer Roster, and peer inspector `Drawer` with embedded Web PTY.
  2. **Routing & Egress**: Exit node selector, split-routing LAN toggle, subnet advertisement.
  3. **Stealth & Anti-DPI**: Magic header scrambling, `Reality` SNI target, `ClientHello` fragmentation, port-hopping & Emergency WSS controls.
  4. **Zero-Trust & ACL**: RFC 8628 device auth view, TPM/ML-KEM status, clickable 2D `src_tag × dst_tag` ACL matrix, SIMD policy simulator.
  5. **Network Services**: MagicDNS FQDN copy & live query resolver, interactive Oxide-Drop staging, Oxide-Funnel ingress list.
  6. **Merkle Ledger & Debug**: Merkle audit proof verification + real-time packet stream filter (`proto:`, `dst:`, `src:`, `is:dropped`).
  7. **Platform & Adapters**: Live daemon RSS (`/proc/self/statm`), uptime, build tag, and notification toggle.
