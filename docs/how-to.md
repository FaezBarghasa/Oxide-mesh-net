# Practical How-To Guides

## Recipe 1: Basic Node Bring-Up (`oxide.toml`)
Create `/etc/oxide-mesh/oxide.toml`:
```toml
mesh_name = "homelab"
tun_name = "oxide0"
mtu = 1420
listen_port = 51820
overlay_ipv4 = "100.64.0.10"
overlay_ipv6 = "fd00:1d:e::10"
enable_dns = true
enable_mss_clamp = true
```
Start the daemon and bring the mesh online:
```bash
sudo oxide-daemon --config /etc/oxide-mesh/oxide.toml
oxide up
oxide status
```

---

## Recipe 2: Run Rootless (No `sudo` / Inside Containers)
If `/dev/net/tun` is unavailable, `oxide-daemon` automatically starts `UserspaceNetstackServer` on `127.0.0.1:1055` (SOCKS5 & HTTP CONNECT):
```bash
oxide-daemon --allow-insecure-local-ws
curl --socks5-hostname 127.0.0.1:1055 http://100.64.0.1:8080/health
```

---

## Recipe 3: Enable Anti-DPI Stealth Profile (Censored Networks)
Add to `oxide.toml`:
```toml
[transport.morphing]
enabled = true
junk_packet_count_min = 2
junk_packet_count_max = 5
handshake_padding_min = 64
handshake_padding_max = 256

[transport.tls_camouflage]
enabled = true
sni_target = "www.microsoft.com"
sni_port = 443
probe_defense_action = "splice"
probe_fallback_target = "www.microsoft.com:443"

[transport.fragmentation]
enabled = true
sni_split_offset = 5
split_delay_ms = 40

[transport.port_hopping]
enabled = true
port_range_start = 20000
port_range_end = 60000
hop_interval_seconds = 30

[transport.cdn_bridge]
enabled = true
cdn_provider = "cloudflare"
edge_domain = "edge.example.com"
ws_path = "/ws/oxide"
use_tls = true
port = 443
```

---

## Recipe 4: Hot-Reload Zero-Trust ACL Rules (`acl.json`)
Create `acl.json` and reload without dropping active QUIC sessions:
```json
[
  {
    "id": "allow-ssh-dev",
    "protocol": "Tcp",
    "port_range": { "start": 22, "end": 22 },
    "action": "Allow"
  }
]
```
```bash
oxide acl reload --file acl.json
```
Both TUN packet forwarding and QUIC bi-streams (`/oxide/ssh/1`, `/oxide/drop/1`, `/oxide/netstack/1`) enforce `AclEngine` immediately.

---

## Recipe 5: Expose Local Services (`serve`, `vhost`, `funnel`)
```bash
# 1. Map local port 8080 to a MagicDNS virtual host
oxide vhost api.mesh.oxide 8080

# 2. Register an Oxide-Serve mesh service
oxide serve 8080 --alias api.mesh.oxide

# 3. Register a public Oxide-Funnel ingress
oxide funnel 8080 --hostname api.funnel.oxide.net
```

---

## Recipe 6: Remote Command (`oxide ssh`) & Verified File Drop (`oxide drop`)
```bash
# Execute a command over /oxide/ssh/1 (0x01)
oxide ssh <peer-node-id> uname -a

# Stream a file over /oxide/drop/1 (0x02) with BLAKE3 verification
oxide drop <peer-node-id> ./release.tar.zst
```
Received files are verified against their 32-byte `blake3` digest and stored in `$XDG_DATA_HOME/oxide-mesh/drop/` (fallback `/tmp/oxide-mesh-drop/`).

---

## Recipe 7: Launch `oxide-ui` Connected to Live `oxide-daemon`
```bash
# 1. Start daemon (writes 0600 token to $XDG_RUNTIME_DIR/oxide-mesh/control.token)
oxide-daemon

# 2. Launch desktop cockpit with the bearer token
OXIDE_CONTROL_TOKEN="$(cat "${XDG_RUNTIME_DIR:-/tmp}/oxide-mesh/control.token")" cargo run -p oxide-ui
```
Press `Ctrl+K` (or `Cmd+K`) anywhere in `oxide-ui` to open the Command Palette.

---

## Recipe 8: Run `systemd` Service on Linux Servers
```bash
./scripts/install.sh --from-dir dist/v1.0.0
sudo systemctl status oxide-daemon
journalctl -u oxide-daemon -f
```

---

## Recipe 9: Run Multi-Node Linux `netns` Verification
```bash
OXIDE_RUN_NETNS=1 sudo -E cargo test -p oxide-daemon --test netns_e2e -- --nocapture
```
