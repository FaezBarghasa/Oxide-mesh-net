# Architecture & Implementation

## 1. Workspace Crate Map

| Crate | Responsibility |
| :--- | :--- |
| `oxide-core` | Core `NodeId`, `OverlayIp`, `OverlayPrefix`, `PacketType`, `NetClock`/`PacketSocket` traits |
| `oxide-crypto` | `Noise_IK` mutual handshake, `ML-KEM-768` hybrid post-quantum KEM, `derive_node_id()` |
| `oxide-protocol` | `WirePacket` framing and shared protocol schemas |
| `oxide-acl` | Exact & SIMD-accelerated `AclEngine` (`Protocol`, `PortRange`, `AclDirection`) |
| `oxide-tun` | Cross-platform TUN device + `tokio::io::unix::AsyncFd::register` + TCP MSS clamping |
| `oxide-dns` | `MagicDnsServer` (UDP `:5353` zero-alloc A/AAAA responder) & OS `DnsWatchdog` (`resolvectl`) |
| `oxide-transport` | `TransportEngine`, `TransportHandle`, `PacketArena`, `ArenaRadixTrie` (`ArcSwap` RCU), `MagicsockEngine`, `DplpmtudEngine`, `PortHopper`, `Reality`, `ClientHello` fragmentation, CDN WSS bridge |
| `oxide-coordinator` | Control plane (`actix-web`), Ed25519 enrollment PoP, CGNAT IPAM, signed `AclPolicy`, `RelayBroker`, Raft cluster |
| `oxide-daemon` | Master supervisor (`DaemonEngine`), `SecureIpcServer` (Unix socket), `WsControlServer` (`postcard`), `UserspaceNetstackServer`, `VirtualHostRouter`, `FunnelService`, QUIC bi-stream mux |
| `oxide-cli` | `oxide` CLI binary |
| `oxide-ui` | Pure-Rust Dioxus 0.7 UI (`desktop` + `wasm32` `web` targets) |
| `oxide-ffi` | C FFI (`oxide_adopt_tun_fd`) for mobile/embedded TUN adoption |
| `oxide-sim` | Deterministic NAT/DPI middlebox chaos simulator |

---

## 2. Data-Plane & Control-Plane Flow

```text
TUN Queue (AsyncFd)
  └─▶ PacketArena (zero-alloc) ─▶ AclEngine (ArcSwap) ─▶ L1 Cache / ArenaRadixTrie (ArcSwap)
        └─▶ TransportHandle::send_datagram_fast (quinn / Noise_IK + ML-KEM-768)

TransportHandle::subscribe_bi_streams()
  └─▶ DaemonEngine::run_bi_stream_mux
        ├─ 0x01 (/oxide/ssh/1)      ─▶ AclEngine(TCP:22)   ─▶ /bin/sh command stream
        ├─ 0x02 (/oxide/drop/1)     ─▶ AclEngine(TCP:4433) ─▶ BLAKE3 verify ─▶ drop inbox
        └─ 0x03 (/oxide/netstack/1) ─▶ AclEngine(TCP:port) ─▶ TcpStream bidirectional relay
```

## 3. Anti-Censorship & DPI Evasion Stack
- **`Reality` Active-Probe Splicing**: Unauthenticated probes without a valid `short_id` are spliced transparently to the configured upstream SNI target.
- **`ClientHello` Fragmentation**: Splits the initial TLS `ClientHello` write across TCP segments to defeat stateless SNI inspectors.
- **Port Hopping & Emergency WSS**: Time-windowed UDP port rotation with automatic circuit-breaker failover to RFC 6455 WSS over TLS (`443`).
