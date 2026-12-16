# Complete Configuration Reference

`oxide-daemon` loads configuration from either **TOML** (`.toml`) or **JSON** (`.json`) via `DaemonConfig::load_from_file(path)` (`oxide-daemon --config /path/to/oxide.toml`). Every field has a safe default via `#[serde(default)]`.

---

## 1. Top-Level `DaemonConfig`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `node_id` | `NodeId` | Random / Key-bound | Node identifier (`ed25519`-derived in enrollment) |
| `mesh_name` | `String` | `"default"` | Logical mesh / tailnet name |
| `coordinator_url` | `Option<String>` | `None` | Coordinator base URL or MQTT host |
| `tun_name` | `String` | `"oxide0"` | Virtual TUN interface name |
| `mtu` | `u16` | `1420` | TUN interface MTU (DPLPMTUD probes from here) |
| `listen_port` | `u16` | `51820` | Primary UDP QUIC listen port |
| `enable_dns` | `bool` | `true` | Start `MagicDnsServer` (`:5353`) + `DnsWatchdog` |
| `enable_mss_clamp` | `bool` | `true` | Dynamic TCP SYN MSS clamping on TUN |
| `socket_path` | `Option<PathBuf>` | `None` | Custom Unix IPC socket path |
| `overlay_ipv4` | `Ipv4Addr` | `100.64.0.42` | Local CGNAT overlay IPv4 |
| `overlay_ipv6` | `Ipv6Addr` | `fd00:1d:e::42` | Local ULA overlay IPv6 |
| `vhost_bind_addr` | `SocketAddr` | `127.0.0.1:8088` | `VirtualHostRouter` HTTP reverse-proxy bind |
| `static_routes` | `Vec<StaticRouteConfig>` | `[]` | Static overlay prefix-to-node mappings |
| `transport` | `TransportProfileConfig` | Defaults | Stealth, Reality, Fragmentation, Port-Hop, WSS |
| `dns` | `DnsProfileConfig` | Defaults | DoH upstream & bootstrap protection |

### `[[static_routes]]`
```toml
[[static_routes]]
prefix = "100.64.0.1/32"
target_node = "<peer-node-id>"
pmtu = 1420
```

---

## 2. Transport & Anti-DPI (`[transport.*]`)

### `[transport.morphing]` (`MorphingConfig`)
Packet header magic scrambling, pre-handshake junk bursts, and padding:
- `enabled` (`bool`)
- `header_magic_init`, `header_magic_response`, `header_magic_data`, `header_magic_keepalive` (`u32`)
- `junk_packet_count_min`, `junk_packet_count_max` (`u8`)
- `junk_packet_size_min`, `junk_packet_size_max` (`u16`)
- `handshake_padding_min`, `handshake_padding_max`, `payload_padding_boundary` (`u16`)

### `[transport.tls_camouflage]` (`TlsCamouflageConfig` — Reality)
Active-probe TLS camouflage:
- `enabled` (`bool`), `sni_target` (`String`), `sni_port` (`u16`)
- `server_public_key` (`String`), `short_ids` (`Vec<String>`)
- `probe_defense_action` (`String`), `probe_fallback_target` (`String`)

### `[transport.fragmentation]` (`FragmentationConfig`)
Splits `ClientHello` / IP packets to bypass stateless SNI inspectors:
- `enabled` (`bool`), `sni_split_offset` (`usize`), `split_delay_ms` (`u64`)
- `force_ip_fragmentation` (`bool`), `fragment_mtu` (`u16`)

### `[transport.port_hopping]` (`PortHoppingProfileConfig`)
- `enabled` (`bool`), `port_range_start` (`u16`), `port_range_end` (`u16`)
- `hop_interval_seconds` (`u64`), `synchronized_prng_seed` (`String`)

### `[transport.tcp_fallback]` (`TcpFallbackConfig`) & `[transport.cdn_bridge]` (`CdnBridgeProfileConfig`)
- `tcp_fallback`: `enabled`, `auto_switch_on_udp_failure`, `udp_failure_threshold_seconds`, `encapsulation_mode`, `relay_host`, `relay_port`, `relay_path`, `headers`
- `cdn_bridge`: `enabled`, `cdn_provider`, `edge_domain`, `ws_path`, `use_tls`, `port`

---

## 3. DNS Protection (`[dns.protection]`)
```toml
[dns.protection]
doh_direct_endpoints = ["https://1.1.1.1/dns-query"]

[dns.protection.bootstraps]
"cloudflare-dns.com" = "1.1.1.1"
```

---

## 4. `oxide-daemon` CLI Flags & Environment Variables

| Flag / Env Var | Default | Purpose |
| :--- | :--- | :--- |
| `--config <path>` | None | Load TOML or JSON `DaemonConfig` |
| `--tun <name>` | `oxide0` | Override TUN interface name |
| `--mtu <u16>` | `1420` | Override interface MTU |
| `--port <u16>` | `51820` | Override UDP listen port |
| `--socket <path>` | Auto | Custom Unix IPC socket |
| `--ws-bind <addr>` | `127.0.0.1:9090` | WebSocket control plane bind address |
| `--allow-insecure-local-ws` | `false` | Disable `Bearer` check on local WS (CI/Playwright only) |
| `--no-dns` / `--no-mss-clamp` | `false` | Disable MagicDNS or TCP MSS clamping |
| `OXIDE_WS_URL` | `ws://127.0.0.1:9090/api/v1/ws/control` | WebSocket URL used by `oxide-ui` |
| `OXIDE_CONTROL_TOKEN` | Unset | Bearer token read by `oxide-ui` (`control.token`) |
| `OXIDE_RUN_NETNS` | Unset | Set `1` to execute `netns_e2e` with `CAP_NET_ADMIN` |
| `RUST_LOG` | `info` | `tracing_subscriber` filter |
