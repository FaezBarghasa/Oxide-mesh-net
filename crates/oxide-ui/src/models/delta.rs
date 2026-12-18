//! State delta framing, control commands, and core lifecycle models

use crate::models::{AclMatrixCell, MerkleAuditLogEntry, PacketStreamEntry, PeerCardData};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeState {
    Connected,
    Connecting,
    Disconnecting,
    Offline,
    EmergencyObfuscation,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NatType {
    FullCone,
    RestrictedCone,
    PortRestricted,
    Symmetric,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportMode {
    DirectUdp,
    MasqueRelay,
    EmergencyWss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WsConnectionStatus {
    Connecting,
    Connected,
    Reconnecting,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RuntimeFootprint {
    pub rss_bytes: u64,
    pub uptime_secs: u64,
    pub wasm_bundle_bytes: u64,
    pub build_etag: String,
    pub tray_hooked: bool,
    pub notifications_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub ingress_bytes_sec: u64,
    pub egress_bytes_sec: u64,
    pub pps_in: u32,
    pub pps_out: u32,
    pub current_mtu: u16,
    pub overlay_ipv4: String,
    pub overlay_ipv6: String,
    pub active_threads: u32,
    pub nat_type: NatType,
    pub throughput_history: Vec<f64>,
    pub latency_history: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStateDelta {
    pub timestamp_ms: u64,
    pub node_state: NodeState,
    pub telemetry: TelemetrySnapshot,
    pub active_peer_count: usize,
    pub active_exit_node: Option<String>,
    pub emergency_transport_active: bool,
    #[serde(default)]
    pub peers: Option<Vec<PeerCardData>>,
    #[serde(default)]
    pub acl_cells: Option<Vec<AclMatrixCell>>,
    #[serde(default)]
    pub merkle_logs: Option<Vec<MerkleAuditLogEntry>>,
    #[serde(default)]
    pub packet_stream: Option<Vec<PacketStreamEntry>>,
    #[serde(default)]
    pub footprint: Option<RuntimeFootprint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlCommand {
    RequestSnapshot,
    SetTunnelState {
        up: bool,
    },
    SetExitNode {
        node_id: Option<String>,
        allow_lan: bool,
    },
    AdvertiseSubnet {
        cidr: String,
        enabled: bool,
    },
    SetObfuscation {
        emergency_wss: bool,
        reality_enabled: bool,
        sni_target: String,
        padding_max_bytes: u16,
    },
    UpdateAclRule {
        src_tag: String,
        dst_tag: String,
        is_allowed: bool,
    },
    ResolveMagicDns {
        query: String,
    },
    VerifyMerkleEntry {
        sequence_num: u64,
    },
    StageDropTransfer {
        peer_id: String,
        filename: String,
        size_bytes: u64,
        blake3_hex: String,
    },
    SetNotificationsEnabled {
        enabled: bool,
    },
    OpenPtySession {
        peer_id: String,
        cols: u16,
        rows: u16,
    },
    PtyInput {
        peer_id: String,
        data: String,
    },
    ClosePtySession {
        peer_id: String,
    },
    WebRtcSignal {
        peer_id: String,
        kind: String,
        payload: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlAck {
    pub ok: bool,
    pub message: String,
    pub dns_resolution: Option<String>,
    pub verified_merkle_seq: Option<u64>,
    pub pty_output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WsServerFrame {
    Delta(Box<DaemonStateDelta>),
    Ack(ControlAck),
    WebRtcSignal {
        from_peer: String,
        kind: String,
        payload: String,
    },
}
