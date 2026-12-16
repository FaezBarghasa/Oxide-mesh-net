# Security & Zero-Trust Model

## 1. Cryptographic Identity & Transport
- **Node Identity**: `NodeId` is deterministically bound to the node's Ed25519 public key (`derive_node_id`).
- **Hybrid Post-Quantum Key Exchange**: `Noise_IK` mutual authentication paired with `ML-KEM-768` hybrid KEM (`oxide-crypto`).
- **mTLS Peer Pinning**: Transport connections verify peer certificates against pinned `NodeId` identities.

## 2. Authorization (`AclEngine`)
- **Hot-Path Packet Filtering**: Every TUN packet is evaluated against `ArcSwap<AclEngine>` before routing.
- **QUIC Bi-Stream Gate**: Incoming `/oxide/ssh/1` (`0x01`), `/oxide/drop/1` (`0x02`), and `/oxide/netstack/1` (`0x03`) streams are checked by `DaemonEngine::evaluate_stream_acl` and rejected with `ERR:ACL_DENIED` if denied.

## 3. Local Control Plane Isolation
- **Unix IPC Socket**: `SecureIpcServer` validates peer credentials (`SO_PEERCRED` on Linux).
- **WebSocket Control Bus**: Binds strictly to loopback (`127.0.0.1:9090`) and requires a per-boot `Authorization: Bearer <token>` stored with `0600` permissions unless `--allow-insecure-local-ws` is explicitly passed.

## 4. Transfer & Process Integrity
- **Oxide-Drop**: Every file transfer carries a 32-byte `blake3` digest verified on receipt before writing to `$XDG_DATA_HOME/oxide-mesh/drop/`.
- **`systemd` Hardening**: `oxide-daemon.service` runs with `NoNewPrivileges=true`, `ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`, and minimal capabilities (`CAP_NET_ADMIN CAP_NET_BIND_SERVICE`).
