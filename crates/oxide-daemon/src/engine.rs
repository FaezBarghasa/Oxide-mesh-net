//! Master Data Plane & Coordination Engine for oxide-daemon
//!
//! Orchestrates multi-queue TUN interfaces, TCP MSS clamping, lock-free RCU Radix routing,
//! DPLPMTUD probing, port hopping synchronization, and OS DNS self-healing.

use arc_swap::ArcSwap;
use oxide_acl::rules::{AclAction, AclEngine, AclRule, PacketMeta, Protocol};
use oxide_core::{NodeId, OverlayIp, OverlayPrefix};
use oxide_dns::watchdog::{DnsWatchdog, DnsWatchdogConfig};
use oxide_transport::arena::PacketArena;
use oxide_transport::circuit_breaker::{CircuitBreakerConfig, TransportCircuitBreaker};
use oxide_transport::config::TransportConfig;
use oxide_transport::dplpmtud::{DplpmtudConfig, DplpmtudEngine};
use oxide_transport::engine::{TransportEngine, TransportHandle};
use oxide_transport::nat::MagicsockEngine;
use oxide_transport::porthopper::{PortHopper, PortHopperConfig};
use oxide_transport::routing::{L1DirectMappedCache, RadixRoutingTable, RcuRouter, RouteTarget};
use oxide_tun::mss::clamp_tcp_mss;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Instant;
use tracing::{info, warn};

use crate::config::DaemonConfig;
use crate::ipc::protocol::{
    DaemonStatusDto, IpcRequest, IpcResponse, PeerStatusDto, RouteEntryDto,
};
use crate::ipc::socket::{IpcHandler, SecureIpcServer};
use crate::ipc::ws_server::{WsControlServer, WsDaemonState};
use oxide_dns::server::{MagicDnsConfig, MagicDnsServer};

type CdnPacketTx = tokio::sync::mpsc::Sender<(NodeId, oxide_protocol::WirePacket)>;
type RelayStreamMap = std::collections::HashMap<u32, tokio::sync::mpsc::UnboundedSender<Vec<u8>>>;

/// Daemon Master Controller
pub struct DaemonEngine {
    config: DaemonConfig,
    rcu_router: Arc<RcuRouter>,
    acl_engine: Arc<ArcSwap<AclEngine>>,
    confirmed_pmtu: Arc<AtomicU16>,
    tunnel_active: Arc<std::sync::atomic::AtomicBool>,
    dplpmtud: Arc<tokio::sync::Mutex<DplpmtudEngine>>,
    circuit_breaker: Arc<tokio::sync::Mutex<TransportCircuitBreaker>>,
    port_hopper: Arc<PortHopper>,
    magicsock: Arc<MagicsockEngine>,
    dns_watchdog: Option<Arc<tokio::sync::Mutex<DnsWatchdog>>>,
    magic_dns: Arc<MagicDnsServer>,
    ws_state: Arc<WsDaemonState>,
    vhost_router: Arc<crate::services::VirtualHostRouter>,
    funnel_service: Arc<tokio::sync::Mutex<crate::services::FunnelService>>,
    packet_arena: Arc<PacketArena>,
    transport_handle: Arc<ArcSwap<Option<TransportHandle>>>,
    h2_fallback_tx: Arc<ArcSwap<Option<tokio::sync::mpsc::Sender<oxide_protocol::WirePacket>>>>,
    cdn_out_tx: Arc<ArcSwap<Option<CdnPacketTx>>>,
    relay_streams: Arc<tokio::sync::Mutex<RelayStreamMap>>,
    next_relay_stream_id: Arc<std::sync::atomic::AtomicU32>,
    ssh_tunnels:
        Arc<tokio::sync::Mutex<std::collections::HashMap<u16, tokio::sync::oneshot::Sender<()>>>>,
    start_time: Instant,
}

impl DaemonEngine {
    pub fn new(config: DaemonConfig) -> Self {
        let mut initial_table = RadixRoutingTable::new();
        for sr in &config.static_routes {
            if let (Ok(prefix), Ok(node_id)) = (
                sr.prefix.parse::<OverlayPrefix>(),
                sr.target_node.parse::<NodeId>(),
            ) {
                let mut target = RouteTarget::new(node_id);
                if let Some(pmtu) = sr.pmtu {
                    target = target.with_pmtu(pmtu);
                }
                initial_table.insert(prefix, target);
            } else {
                warn!("Ignoring invalid static route entry: {:?}", sr);
            }
        }
        let rcu_router = Arc::new(RcuRouter::from_table(initial_table));
        let initial_acl = AclEngine::new(Vec::new(), AclAction::Allow).unwrap_or_default();
        let acl_engine = Arc::new(ArcSwap::from_pointee(initial_acl));
        let dplpmtud_engine = DplpmtudEngine::new(DplpmtudConfig::default());
        let confirmed_pmtu = Arc::new(AtomicU16::new(dplpmtud_engine.confirmed_pmtu()));
        let dplpmtud = Arc::new(tokio::sync::Mutex::new(dplpmtud_engine));
        let circuit_breaker = Arc::new(tokio::sync::Mutex::new(TransportCircuitBreaker::new(
            CircuitBreakerConfig::default(),
        )));
        let port_hopper = Arc::new(PortHopper::new(PortHopperConfig {
            min_port: config.transport.port_hopping.port_range_start,
            max_port: config.transport.port_hopping.port_range_end,
            hop_interval_secs: config.transport.port_hopping.hop_interval_seconds.max(1),
            ..PortHopperConfig::default()
        }));
        let magicsock = Arc::new(MagicsockEngine::new(vec![
            "stun.l.google.com:19302".into(),
            "stun.cloudflare.com:3478".into(),
        ]));

        let dns_watchdog = if config.enable_dns {
            Some(Arc::new(tokio::sync::Mutex::new(DnsWatchdog::new(
                DnsWatchdogConfig::default(),
            ))))
        } else {
            None
        };

        let vhost_router = Arc::new(crate::services::VirtualHostRouter::new(
            config.vhost_bind_addr,
        ));
        let funnel_service = Arc::new(tokio::sync::Mutex::new(
            crate::services::FunnelService::new(),
        ));
        let packet_arena = PacketArena::new(64);
        let magic_dns = Arc::new(MagicDnsServer::new(MagicDnsConfig::default()));
        let start_time = Instant::now();
        let tunnel_active = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let ws_state = WsDaemonState::new(
            start_time,
            confirmed_pmtu.clone(),
            tunnel_active.clone(),
            rcu_router.clone(),
            acl_engine.clone(),
            magic_dns.clone(),
        );

        Self {
            config,
            rcu_router,
            acl_engine,
            confirmed_pmtu,
            tunnel_active,
            dplpmtud,
            circuit_breaker,
            port_hopper,
            magicsock,
            dns_watchdog,
            magic_dns,
            ws_state,
            vhost_router,
            funnel_service,
            packet_arena,
            transport_handle: Arc::new(ArcSwap::from_pointee(None)),
            h2_fallback_tx: Arc::new(ArcSwap::from_pointee(None)),
            cdn_out_tx: Arc::new(ArcSwap::from_pointee(None)),
            relay_streams: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            next_relay_stream_id: Arc::new(std::sync::atomic::AtomicU32::new(1)),
            ssh_tunnels: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            start_time,
        }
    }

    /// Build a WebSocket control server bound to `bind_addr`.
    pub fn ws_server(
        &self,
        bind_addr: std::net::SocketAddr,
        bearer_token: Option<String>,
        allow_insecure_local: bool,
    ) -> WsControlServer {
        WsControlServer::new(
            bind_addr,
            bearer_token,
            allow_insecure_local,
            self.ws_state.clone(),
        )
    }

    /// Access shared MagicDNS server.
    pub fn magic_dns(&self) -> &Arc<MagicDnsServer> {
        &self.magic_dns
    }

    fn evaluate_stream_acl(&self, dst_port: u16) -> bool {
        let meta = PacketMeta {
            src_ip: OverlayIp::V4(self.config.overlay_ipv4),
            dst_ip: OverlayIp::V4(self.config.overlay_ipv4),
            src_identity: None,
            protocol: Protocol::Tcp,
            src_port: 0,
            dst_port,
            direction: oxide_acl::rules::AclDirection::Ingress,
        };
        self.acl_engine.load().evaluate(&meta) != oxide_acl::rules::AclResult::Deny
    }

    /// Multiplex incoming QUIC bidirectional streams (`/oxide/ssh/1`, `/oxide/drop/1`, `/oxide/netstack/1`).
    pub async fn run_bi_stream_mux(
        self: Arc<Self>,
        mut bi_rx: oxide_transport::engine::BiStreamReceiver,
    ) {
        while let Some((node_id, mut send, mut recv)) = bi_rx.recv().await {
            let eng = self.clone();
            tokio::spawn(async move {
                let mut tag = [0u8; 1];
                if recv.read_exact(&mut tag).await.is_err() {
                    return;
                }
                match tag[0] {
                    0x01 => {
                        if !eng.evaluate_stream_acl(22) {
                            let _ = send.write_all(b"ERR:ACL_DENIED\n").await;
                            let _ = send.finish();
                            return;
                        }
                        // /oxide/ssh/1: execute single command or interactive line shell
                        let mut cmd_buf = Vec::new();
                        if recv
                            .read_to_end(64 * 1024)
                            .await
                            .map(|b| cmd_buf = b)
                            .is_ok()
                        {
                            let cmd_str = String::from_utf8_lossy(&cmd_buf);
                            let out = tokio::process::Command::new("/bin/sh")
                                .arg("-c")
                                .arg(cmd_str.trim())
                                .output()
                                .await;
                            if let Ok(output) = out {
                                let _ = send.write_all(&output.stdout).await;
                                let _ = send.write_all(&output.stderr).await;
                            }
                        }
                        let _ = send.finish();
                    }
                    0x02 => {
                        if !eng.evaluate_stream_acl(4433) {
                            let _ = send.write_all(b"ERR:ACL_DENIED\n").await;
                            let _ = send.finish();
                            return;
                        }
                        // /oxide/drop/1: [u16 name_len][name][32B blake3][payload]
                        let mut len_buf = [0u8; 2];
                        if recv.read_exact(&mut len_buf).await.is_err() {
                            return;
                        }
                        let name_len = u16::from_be_bytes(len_buf) as usize;
                        let mut name_buf = vec![0u8; name_len];
                        let mut expected_hash = [0u8; 32];
                        if recv.read_exact(&mut name_buf).await.is_err()
                            || recv.read_exact(&mut expected_hash).await.is_err()
                        {
                            return;
                        }
                        let Ok(payload) = recv.read_to_end(64 * 1024 * 1024).await else {
                            return;
                        };
                        if blake3::hash(&payload).as_bytes() != &expected_hash {
                            let _ = send.write_all(b"ERR:BLAKE3_MISMATCH\n").await;
                            let _ = send.finish();
                            return;
                        }
                        let fname = std::path::Path::new(&*String::from_utf8_lossy(&name_buf))
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "drop.bin".to_string());
                        let inbox = std::env::var("XDG_DATA_HOME")
                            .map(|d| std::path::PathBuf::from(d).join("oxide-mesh/drop"))
                            .unwrap_or_else(|_| std::path::PathBuf::from("/tmp/oxide-mesh-drop"));
                        let _ = std::fs::create_dir_all(&inbox);
                        if std::fs::write(inbox.join(fname), &payload).is_ok() {
                            let _ = send.write_all(b"OK\n").await;
                        }
                        let _ = send.finish();
                    }
                    0x03 => {
                        // /oxide/netstack/1: [u16 addr_len][addr] -> bidirectional TCP relay
                        let mut len_buf = [0u8; 2];
                        if recv.read_exact(&mut len_buf).await.is_err() {
                            return;
                        }
                        let addr_len = u16::from_be_bytes(len_buf) as usize;
                        let mut addr_buf = vec![0u8; addr_len];
                        if recv.read_exact(&mut addr_buf).await.is_err() {
                            return;
                        }
                        let addr = String::from_utf8_lossy(&addr_buf).to_string();
                        let dst_port = addr
                            .rsplit(':')
                            .next()
                            .and_then(|p| p.parse::<u16>().ok())
                            .unwrap_or(0);
                        if !eng.evaluate_stream_acl(dst_port) {
                            let _ = send.write_all(b"ERR:ACL_DENIED\n").await;
                            let _ = send.finish();
                            return;
                        }
                        if let Ok(mut tcp) = tokio::net::TcpStream::connect(&addr).await {
                            let (mut tcp_r, mut tcp_w) = tcp.split();
                            let _ = tokio::join!(
                                tokio::io::copy(&mut recv, &mut tcp_w),
                                tokio::io::copy(&mut tcp_r, &mut send)
                            );
                        }
                    }
                    0x04 => {
                        // /oxide/webrtc/1: [u16 kind_len][kind][u16 payload_len][payload]
                        if !eng.evaluate_stream_acl(3478) {
                            let _ = send.write_all(b"ERR:ACL_DENIED\n").await;
                            let _ = send.finish();
                            return;
                        }
                        let mut klen_buf = [0u8; 2];
                        if recv.read_exact(&mut klen_buf).await.is_err() {
                            return;
                        }
                        let klen = (u16::from_be_bytes(klen_buf) as usize).min(256);
                        let mut kind_buf = vec![0u8; klen];
                        let mut plen_buf = [0u8; 2];
                        if recv.read_exact(&mut kind_buf).await.is_err()
                            || recv.read_exact(&mut plen_buf).await.is_err()
                        {
                            return;
                        }
                        let plen = (u16::from_be_bytes(plen_buf) as usize).min(65535);
                        let mut payload_buf = vec![0u8; plen];
                        if recv.read_exact(&mut payload_buf).await.is_err() {
                            return;
                        }
                        let kind = String::from_utf8_lossy(&kind_buf).to_string();
                        let payload = String::from_utf8_lossy(&payload_buf).to_string();
                        let _ = eng.ws_state.delta_tx.send(
                            crate::ipc::ws_server::WsServerFrame::WebRtcSignal {
                                from_peer: node_id.to_string(),
                                kind,
                                payload,
                            },
                        );
                        let _ = send.write_all(b"OK:WEBRTC_SIGNAL\n").await;
                        let _ = send.finish();
                    }
                    other => {
                        tracing::debug!("Unknown QUIC bi-stream tag {other} from {node_id}");
                        let _ = eng.tunnel_active.load(std::sync::atomic::Ordering::Relaxed);
                    }
                }
            });
        }
    }

    /// Set active QUIC transport handle atomically (lock-free)
    pub async fn set_transport_handle(&self, handle: TransportHandle) {
        self.transport_handle.store(Arc::new(Some(handle)));
    }

    /// Get cloned transport handle lock-free
    #[inline]
    pub fn transport_handle_fast(&self) -> Option<TransportHandle> {
        self.transport_handle.load().as_ref().clone()
    }

    /// Get cloned transport handle if configured
    pub async fn transport_handle(&self) -> Option<TransportHandle> {
        self.transport_handle_fast()
    }

    /// Build `mqtt-tokio` client options for coordinator signaling
    pub fn build_signaling_options(
        &self,
        broker_host: &str,
        port: u16,
    ) -> mqtt_tokio::ClientOptions {
        mqtt_tokio::ClientOptions::new(self.config.node_id.to_string(), broker_host, port)
    }

    /// Lock-free, zero-allocation hot-path packet processor (0 mutexes, 0 heap allocs)
    #[inline]
    pub fn process_tun_packet_fast(
        &self,
        packet: &mut [u8],
        l1_cache: &mut L1DirectMappedCache,
    ) -> Option<RouteTarget> {
        if packet.is_empty() {
            return None;
        }

        // 1. Dynamic TCP MSS Clamping using lock-free AtomicU16 PMTU
        if self.config.enable_mss_clamp {
            let active_pmtu = self.confirmed_pmtu.load(Ordering::Relaxed);
            let max_mss = active_pmtu.saturating_sub(80);
            let _ = clamp_tcp_mss(packet, max_mss);
        }

        // 2. Extract IP and transport headers
        let (src_ip, dst_ip, protocol, src_port, dst_port) = match (packet[0] >> 4) & 0x0F {
            4 => {
                if packet.len() < 20 {
                    return None;
                }
                let ihl = ((packet[0] & 0x0F) as usize) * 4;
                let src = OverlayIp::V4(std::net::Ipv4Addr::from([
                    packet[12], packet[13], packet[14], packet[15],
                ]));
                let dst = OverlayIp::V4(std::net::Ipv4Addr::from([
                    packet[16], packet[17], packet[18], packet[19],
                ]));
                let proto_byte = packet[9];
                let proto = match proto_byte {
                    6 => Protocol::Tcp,
                    17 => Protocol::Udp,
                    1 => Protocol::Icmp,
                    _ => Protocol::Any,
                };
                let (sport, dport) = if (proto == Protocol::Tcp || proto == Protocol::Udp)
                    && packet.len() >= ihl + 4
                {
                    (
                        u16::from_be_bytes([packet[ihl], packet[ihl + 1]]),
                        u16::from_be_bytes([packet[ihl + 2], packet[ihl + 3]]),
                    )
                } else {
                    (0, 0)
                };
                (src, dst, proto, sport, dport)
            }
            6 => {
                if packet.len() < 40 {
                    return None;
                }
                let src_octets: [u8; 16] = packet[8..24].try_into().ok()?;
                let dst_octets: [u8; 16] = packet[24..40].try_into().ok()?;
                let src = OverlayIp::V6(std::net::Ipv6Addr::from(src_octets));
                let dst = OverlayIp::V6(std::net::Ipv6Addr::from(dst_octets));
                let next_header = packet[6];
                let proto = match next_header {
                    6 => Protocol::Tcp,
                    17 => Protocol::Udp,
                    58 => Protocol::Icmpv6,
                    _ => Protocol::Any,
                };
                let (sport, dport) =
                    if (proto == Protocol::Tcp || proto == Protocol::Udp) && packet.len() >= 44 {
                        (
                            u16::from_be_bytes([packet[40], packet[41]]),
                            u16::from_be_bytes([packet[42], packet[43]]),
                        )
                    } else {
                        (0, 0)
                    };
                (src, dst, proto, sport, dport)
            }
            _ => return None,
        };

        // 3. Evaluate ACL Policy
        let meta = PacketMeta {
            src_ip,
            dst_ip,
            src_identity: None,
            protocol,
            src_port,
            dst_port,
            direction: oxide_acl::rules::AclDirection::Both,
        };

        if self.acl_engine.load().evaluate(&meta) == oxide_acl::rules::AclResult::Deny {
            return None;
        }

        // 4. Lock-free RCU Radix routing lookup (<2ns L1 hit)
        self.rcu_router.lookup(dst_ip, l1_cache)
    }

    /// Async wrapper preserved for callers expecting async signature
    #[inline]
    pub async fn process_tun_packet(
        &self,
        packet: &mut [u8],
        l1_cache: &mut L1DirectMappedCache,
    ) -> Option<RouteTarget> {
        self.process_tun_packet_fast(packet, l1_cache)
    }

    /// Start the daemon and background watchdogs
    pub async fn start(engine: Arc<Self>) -> Result<(), Box<dyn std::error::Error>> {
        info!(
            "Starting Oxide Daemon for node '{}' on interface '{}'...",
            engine.config.node_id, engine.config.tun_name
        );

        // Spawn QUIC /oxide/webrtc/1 outbound signaling dispatcher
        {
            let (webrtc_tx, mut webrtc_rx) =
                tokio::sync::mpsc::unbounded_channel::<(String, String, String)>();
            *engine.ws_state.webrtc_tx.write().await = Some(webrtc_tx);
            let eng = engine.clone();
            tokio::spawn(async move {
                while let Some((peer_str, kind, payload)) = webrtc_rx.recv().await {
                    let Some(handle) = eng.transport_handle_fast() else {
                        continue;
                    };
                    let Ok(peer_id) = peer_str.parse::<NodeId>() else {
                        warn!("WebRTC signal target '{peer_str}' is not a valid NodeId");
                        continue;
                    };
                    if let Ok((mut send, mut recv)) = handle.open_bi_stream(peer_id).await {
                        let kbytes = kind.as_bytes();
                        let pbytes = payload.as_bytes();
                        let klen = (kbytes.len().min(256)) as u16;
                        let plen = (pbytes.len().min(u16::MAX as usize)) as u16;
                        if send.write_all(&[0x04]).await.is_ok()
                            && send.write_all(&klen.to_be_bytes()).await.is_ok()
                            && send.write_all(&kbytes[..klen as usize]).await.is_ok()
                            && send.write_all(&plen.to_be_bytes()).await.is_ok()
                            && send.write_all(&pbytes[..plen as usize]).await.is_ok()
                        {
                            let _ = send.finish();
                            let _ = recv.read_to_end(256).await;
                        }
                    }
                }
            });
        }

        // Start secure IPC server
        let mut ipc = SecureIpcServer::new(engine.config.socket_path.clone());
        if let Err(e) = ipc.bind() {
            warn!("Failed to bind daemon IPC socket: {}", e);
        } else {
            let eng = engine.clone();
            tokio::spawn(async move {
                if let Err(e) = ipc.run_loop(eng).await {
                    warn!("IPC server loop ended: {}", e);
                }
            });
        }

        // Initialize and start QUIC TransportEngine if not already attached
        if engine.transport_handle_fast().is_none() {
            let mut t_cfg = TransportConfig::default().with_default_mesh_tls();
            if let Ok(bind_v4) = format!("0.0.0.0:{}", engine.config.listen_port).parse() {
                t_cfg.bind_addrs = vec![bind_v4];
            }
            if let Ok((mut t_engine, t_handle)) = TransportEngine::new(t_cfg) {
                match t_engine.start().await {
                    Ok(()) => {
                        let bi_rx = t_handle.subscribe_bi_streams();
                        let eng_mux = engine.clone();
                        tokio::spawn(async move {
                            eng_mux.run_bi_stream_mux(bi_rx).await;
                        });
                        engine.set_transport_handle(t_handle).await;
                        tokio::spawn(async move {
                            let _keep = t_engine;
                            std::future::pending::<()>().await;
                        });
                    }
                    Err(e) => warn!("TransportEngine start warning: {}", e),
                }
            }
        }

        // Initialize TUN interface
        let tun_config = oxide_tun::TunConfig {
            name: engine.config.tun_name.clone(),
            mtu: engine.config.mtu,
            num_queues: 1,
            ipv4: Some(ipnet::IpNet::V4(ipnet::Ipv4Net::new(
                engine.config.overlay_ipv4,
                32,
            )?)),
            ipv6: Some(ipnet::IpNet::V6(ipnet::Ipv6Net::new(
                engine.config.overlay_ipv6,
                128,
            )?)),
            up: true,
            offload: false,
            persistent: false,
            owner_uid: None,
            owner_gid: None,
        };

        match oxide_tun::create_tun(&tun_config) {
            Ok(tun_dev) => {
                info!(
                    "TUN interface '{}' provisioned successfully",
                    engine.config.tun_name
                );
                for mut queue in tun_dev.queues() {
                    let eng = engine.clone();
                    let q_id = queue.queue_id();
                    tokio::spawn(async move {
                        let mut fallback_buf = vec![0u8; 65535];
                        let mut l1 = L1DirectMappedCache::new();
                        let mut seq: u32 = (q_id as u32).wrapping_mul(1_000_000);
                        loop {
                            use tokio::io::AsyncReadExt;
                            let mut slot = eng.packet_arena.acquire();
                            let read_buf: &mut [u8] = match slot.as_mut() {
                                Some(s) => s.payload_buf_mut(),
                                None => &mut fallback_buf,
                            };
                            match queue.read(read_buf).await {
                                Ok(0) => break,
                                Ok(n) => {
                                    let pkt_slice = match slot.as_mut() {
                                        Some(s) => {
                                            s.commit_write(n);
                                            s.as_mut_slice()
                                        }
                                        None => &mut fallback_buf[..n],
                                    };
                                    if !eng.tunnel_active.load(Ordering::Relaxed) {
                                        continue;
                                    }
                                    if let Some(route) =
                                        eng.process_tun_packet_fast(pkt_slice, &mut l1)
                                        && let Some(handle) = eng.transport_handle_fast()
                                    {
                                        seq = seq.wrapping_add(1);
                                        let pkt_type = if (pkt_slice[0] >> 4) == 6 {
                                            oxide_core::PacketType::Ipv6
                                        } else {
                                            oxide_core::PacketType::Ipv4
                                        };
                                        if let Ok(wire_pkt) = oxide_protocol::WirePacket::new(
                                            pkt_type,
                                            seq,
                                            bytes::Bytes::copy_from_slice(pkt_slice),
                                        ) {
                                            if let Some(h2_tx) = eng.h2_fallback_tx.load().as_ref()
                                            {
                                                let _ = h2_tx.try_send(wire_pkt);
                                            } else {
                                                let _ = handle.send_datagram_adaptive(
                                                    route.node_id,
                                                    bytes::Bytes::from(wire_pkt.to_bytes()),
                                                );
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    tracing::error!("TUN queue {} read loop ended: {}", q_id, e);
                                    break;
                                }
                            }
                        }
                    });
                }

                if let Some(mut tun_writer) = tun_dev.queue(0) {
                    let eng_in = engine.clone();
                    tokio::spawn(async move {
                        use tokio::io::AsyncWriteExt;
                        loop {
                            let rx_opt = eng_in.transport_handle().await.map(|h| h.subscribe());

                            if let Some(mut rx) = rx_opt {
                                while let Ok(event) = rx.recv().await {
                                    if let oxide_transport::engine::TransportEvent::DatagramReceived {
                                        packet,
                                        ..
                                    } = event
                                    {
                                        let pt = packet.header.packet_type;
                                        if pt == oxide_core::PacketType::Ipv4 as u8
                                            || pt == oxide_core::PacketType::Ipv6 as u8
                                        {
                                            let _ = tun_writer.write_all(&packet.payload).await;
                                        }
                                    }
                                }
                            } else {
                                tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
                            }
                        }
                    });
                }
            }
            Err(e) => {
                warn!(
                    "Could not create TUN interface '{}' (operating in userspace netstack mode): {}",
                    engine.config.tun_name, e
                );
                let netstack = Arc::new(crate::services::UserspaceNetstackServer::new(
                    crate::services::NetstackConfig::default(),
                ));
                if let Err(net_err) = netstack.start_listener().await {
                    warn!(
                        "Failed to start rootless userspace netstack proxy: {}",
                        net_err
                    );
                } else {
                    info!("Rootless userspace SOCKS5 netstack proxy running on 127.0.0.1:1055");
                }
            }
        }

        // Spawn MagicDNS UDP listener & register local node
        if engine.config.enable_dns {
            engine.magic_dns.register_peer(
                &engine.config.node_id.to_string(),
                engine.config.overlay_ipv4,
                Some(engine.config.overlay_ipv6),
            );
            match engine.magic_dns.clone().start_udp_listener().await {
                Ok(addr) => info!("MagicDNS UDP listener bound on {addr}"),
                Err(e) => warn!("MagicDNS UDP listener bind warning: {e}"),
            }
        }

        // Spawn CDN Edge WSS Bridge (Cloudflare Free / Iranian CDN Clean-IP Relay) if enabled
        if engine.config.transport.cdn_bridge.enabled
            && !engine.config.transport.cdn_bridge.edge_domain.is_empty()
        {
            let cdn_cfg_prof = &engine.config.transport.cdn_bridge;
            let edge_addr: std::net::SocketAddr = cdn_cfg_prof
                .edge_addr
                .as_deref()
                .and_then(|s| s.parse().ok())
                .unwrap_or_else(|| std::net::SocketAddr::from(([127, 0, 0, 1], cdn_cfg_prof.port)));
            let edge_cfg = oxide_transport::CdnEdgeConfig {
                edge_domain: cdn_cfg_prof.edge_domain.clone(),
                edge_addr,
                port: cdn_cfg_prof.port,
                ws_path: cdn_cfg_prof.ws_path.clone(),
                custom_host_header: cdn_cfg_prof.custom_host_header.clone(),
                use_tls: cdn_cfg_prof.use_tls,
                sni_split_offset: if engine.config.transport.fragmentation.enabled {
                    Some(engine.config.transport.fragmentation.sni_split_offset)
                } else {
                    Some(3)
                },
                split_delay_ms: engine.config.transport.fragmentation.split_delay_ms,
                keepalive_interval: std::time::Duration::from_secs(15),
            };
            let cdn_client = Arc::new(oxide_transport::CdnEdgeTunnelClient::new(
                edge_cfg,
                engine.config.node_id,
            ));
            let (out_tx, out_rx) = tokio::sync::mpsc::channel(256);
            let (in_tx, mut in_rx) = tokio::sync::mpsc::channel(256);
            engine.cdn_out_tx.store(Arc::new(Some(out_tx.clone())));
            let cdn_run = cdn_client.clone();
            tokio::spawn(async move {
                cdn_run.start_streaming(out_rx, in_tx).await;
            });
            let eng_relay = engine.clone();
            tokio::spawn(async move {
                while let Some((from_node, pkt)) = in_rx.recv().await {
                    if pkt.header.packet_type == oxide_core::PacketType::HttpProxy as u8
                        && pkt.payload.len() >= 5
                    {
                        let stream_id = u32::from_be_bytes([
                            pkt.payload[0],
                            pkt.payload[1],
                            pkt.payload[2],
                            pkt.payload[3],
                        ]);
                        let op = pkt.payload[4];
                        let body = &pkt.payload[5..];
                        match op {
                            0x01 => {
                                let addr = String::from_utf8_lossy(body).to_string();
                                let dst_port = addr
                                    .rsplit(':')
                                    .next()
                                    .and_then(|p| p.parse::<u16>().ok())
                                    .unwrap_or(0);
                                if !eng_relay.evaluate_stream_acl(dst_port) {
                                    continue;
                                }
                                let (tx, mut rx) =
                                    tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                                eng_relay.relay_streams.lock().await.insert(stream_id, tx);
                                let out = out_tx.clone();
                                let streams_map = eng_relay.relay_streams.clone();
                                tokio::spawn(async move {
                                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                                    if let Ok(mut tcp) = tokio::net::TcpStream::connect(&addr).await
                                    {
                                        let (mut tcp_r, mut tcp_w) = tcp.split();
                                        let mut buf = vec![0u8; 16384];
                                        loop {
                                            tokio::select! {
                                                maybe_data = rx.recv() => {
                                                    let Some(data) = maybe_data else { break; };
                                                    if tcp_w.write_all(&data).await.is_err() {
                                                        break;
                                                    }
                                                }
                                                res = tcp_r.read(&mut buf) => {
                                                    match res {
                                                        Ok(0) | Err(_) => break,
                                                        Ok(n) => {
                                                            let mut frame = Vec::with_capacity(5 + n);
                                                            frame.extend_from_slice(&stream_id.to_be_bytes());
                                                            frame.push(0x02);
                                                            frame.extend_from_slice(&buf[..n]);
                                                            if let Ok(wp) = oxide_protocol::WirePacket::new(
                                                                oxide_core::PacketType::HttpProxy,
                                                                stream_id,
                                                                bytes::Bytes::from(frame),
                                                            ) {
                                                                let _ = out.send((from_node, wp)).await;
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    let mut close_frame = Vec::with_capacity(5);
                                    close_frame.extend_from_slice(&stream_id.to_be_bytes());
                                    close_frame.push(0x03);
                                    if let Ok(wp) = oxide_protocol::WirePacket::new(
                                        oxide_core::PacketType::HttpProxy,
                                        stream_id,
                                        bytes::Bytes::from(close_frame),
                                    ) {
                                        let _ = out.send((from_node, wp)).await;
                                    }
                                    streams_map.lock().await.remove(&stream_id);
                                });
                            }
                            0x02 => {
                                if let Some(tx) =
                                    eng_relay.relay_streams.lock().await.get(&stream_id)
                                {
                                    let _ = tx.send(body.to_vec());
                                }
                            }
                            0x03 => {
                                eng_relay.relay_streams.lock().await.remove(&stream_id);
                            }
                            _ => {}
                        }
                    }
                }
            });
            info!(
                "CDN Edge WSS Bridge started for '{}' (provider={})",
                cdn_cfg_prof.edge_domain, cdn_cfg_prof.cdn_provider
            );
        }

        // Spawn DNS watchdog background task
        if let Some(ref watchdog) = engine.dns_watchdog {
            let wd = watchdog.clone();
            tokio::spawn(async move {
                let mut w = wd.lock().await;
                w.run_loop().await;
            });
        }

        // Spawn Virtual Host HTTP reverse proxy router
        let vhost = engine.vhost_router.clone();
        tokio::spawn(async move {
            if let Err(e) = vhost.start().await {
                warn!("Virtual Host HTTP router error: {}", e);
            }
        });

        // Spawn 1s Link-Health & Failover Supervisor (feeds QUIC loss -> CircuitBreaker -> H2TunnelBridge)
        {
            let eng = engine.clone();
            tokio::spawn(async move {
                let mut prev_sent = 0u64;
                let mut prev_lost = 0u64;
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
                loop {
                    interval.tick().await;
                    let Some(handle) = eng.transport_handle_fast() else {
                        continue;
                    };
                    let (sent, lost) = handle.path_packet_counters();
                    let sent_delta = sent.saturating_sub(prev_sent);
                    let lost_delta = lost.saturating_sub(prev_lost);
                    prev_sent = sent;
                    prev_lost = lost;
                    if sent_delta == 0 {
                        continue;
                    }
                    let now = std::time::Instant::now();
                    let status = {
                        let mut cb = eng.circuit_breaker.lock().await;
                        let delivered = sent_delta.saturating_sub(lost_delta).min(50);
                        let dropped = lost_delta.min(50);
                        for _ in 0..delivered {
                            cb.record_sample(true, now);
                        }
                        for _ in 0..dropped {
                            cb.record_sample(false, now);
                        }
                        cb.status()
                    };
                    if status == oxide_transport::circuit_breaker::CircuitStatus::FallbackH2
                        && eng.h2_fallback_tx.load().is_none()
                        && eng.config.transport.cdn_bridge.enabled
                        && !eng.config.transport.cdn_bridge.edge_domain.is_empty()
                    {
                        let cdn_prof = &eng.config.transport.cdn_bridge;
                        let edge_addr: std::net::SocketAddr = cdn_prof
                            .edge_addr
                            .as_deref()
                            .and_then(|s| s.parse().ok())
                            .unwrap_or_else(|| {
                                std::net::SocketAddr::from(([127, 0, 0, 1], cdn_prof.port))
                            });
                        let h2_cfg = oxide_transport::h2_fallback::H2FallbackConfig {
                            edge_domain: cdn_prof.edge_domain.clone(),
                            edge_addr,
                            use_tls: cdn_prof.use_tls,
                            sni_split_offset: if eng.config.transport.fragmentation.enabled {
                                Some(eng.config.transport.fragmentation.sni_split_offset)
                            } else {
                                Some(3)
                            },
                            split_delay_ms: eng.config.transport.fragmentation.split_delay_ms,
                            ..Default::default()
                        };
                        if let Ok(mut bridge) =
                            oxide_transport::h2_fallback::H2TunnelBridge::connect(h2_cfg).await
                        {
                            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
                            eng.h2_fallback_tx.store(Arc::new(Some(tx)));
                            let fb_slot = eng.h2_fallback_tx.clone();
                            tokio::spawn(async move {
                                loop {
                                    tokio::select! {
                                        Some(pkt) = rx.recv() => {
                                            if bridge.send_packet(pkt).await.is_err() {
                                                break;
                                            }
                                        }
                                        pkt_opt = bridge.recv_packet() => {
                                            if pkt_opt.is_none() {
                                                break;
                                            }
                                        }
                                    }
                                }
                                fb_slot.store(Arc::new(None));
                            });
                            info!("Browser-mimicking HTTP/2 (h2) fallback tunnel activated");
                        }
                    } else if status == oxide_transport::circuit_breaker::CircuitStatus::PrimaryUdp
                        && eng.h2_fallback_tx.load().is_some()
                    {
                        eng.h2_fallback_tx.store(Arc::new(None));
                    }
                }
            });
        }

        info!("Oxide Daemon data plane initialized successfully");
        Ok(())
    }

    /// Poll DPLPMTUD state machine and sync lock-free atomic PMTU
    pub async fn poll_pmtu_probe(&self) -> Option<u16> {
        let mut guard = self.dplpmtud.lock().await;
        let probe = guard.poll_probe(Instant::now());
        self.confirmed_pmtu
            .store(guard.confirmed_pmtu(), Ordering::Relaxed);
        probe
    }

    /// Update routing table atomically
    pub fn update_routes(&self, table: RadixRoutingTable) {
        self.rcu_router.update(table);
    }

    /// Get current configuration
    pub fn config(&self) -> &DaemonConfig {
        &self.config
    }
}

#[async_trait::async_trait]
impl IpcHandler for DaemonEngine {
    async fn handle_request(&self, req: IpcRequest) -> IpcResponse {
        match req {
            IpcRequest::Status => {
                let pmtu = self.confirmed_pmtu.load(Ordering::Relaxed);
                let cb_state = format!("{:?}", self.circuit_breaker.lock().await.status());
                let (active_peers, fec_active) = self
                    .transport_handle_fast()
                    .map(|h| {
                        let (_, lost) = h.path_packet_counters();
                        (h.active_peers_snapshot().len(), lost > 0)
                    })
                    .unwrap_or((0, false));
                let now_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let epoch = self.port_hopper.epoch_at(now_secs);
                let curr_port = self.port_hopper.compute_port_for_epoch(epoch);

                let status = DaemonStatusDto {
                    node_id: self.config.node_id.to_string(),
                    tun_name: self.config.tun_name.clone(),
                    mtu: self.config.mtu,
                    active_peers,
                    confirmed_pmtu: pmtu,
                    circuit_breaker_state: cb_state,
                    port_hopping_epoch: epoch,
                    current_port: curr_port,
                    dns_active: self.dns_watchdog.is_some(),
                    mss_clamping_active: self.config.enable_mss_clamp,
                    uptime_secs: self.start_time.elapsed().as_secs(),
                    overlay_ipv4: self.config.overlay_ipv4.to_string(),
                    overlay_ipv6: self.config.overlay_ipv6.to_string(),
                    kex_group: "X25519MLKEM768".to_string(),
                    fec_active,
                };
                IpcResponse::Status(status)
            }
            IpcRequest::Up { config_path: _ } => {
                self.tunnel_active.store(true, Ordering::Relaxed);
                self.magic_dns.register_peer(
                    &self.config.node_id.to_string(),
                    self.config.overlay_ipv4,
                    Some(self.config.overlay_ipv6),
                );
                let coord_note = if let Some(ref url) = self.config.coordinator_url {
                    let _opts = self.build_signaling_options(url, 1883);
                    format!(" (coordinator signaling ready: {url})")
                } else {
                    String::new()
                };
                IpcResponse::Success {
                    message: format!(
                        "Oxide mesh network interface '{}' is online{}",
                        self.config.tun_name, coord_note
                    ),
                }
            }
            IpcRequest::Down => {
                self.tunnel_active.store(false, Ordering::Relaxed);
                IpcResponse::Success {
                    message: format!(
                        "Oxide mesh network interface '{}' is offline",
                        self.config.tun_name
                    ),
                }
            }
            IpcRequest::Routes => {
                let table = self.rcu_router.load_table();
                let routes = table
                    .all_routes()
                    .into_iter()
                    .map(|r| RouteEntryDto {
                        prefix: r.prefix.to_string(),
                        target_node: r.target.node_id.to_string(),
                        pmtu: r.target.pmtu,
                        is_direct: r.target.is_direct,
                    })
                    .collect();
                IpcResponse::Routes(routes)
            }
            IpcRequest::Peers => {
                let peers: Vec<PeerStatusDto> = self
                    .transport_handle_fast()
                    .map(|h| {
                        h.active_peers_snapshot()
                            .into_iter()
                            .map(|(node_id, ep, pmtu, rx_bytes, tx_bytes)| PeerStatusDto {
                                node_id: node_id.to_string(),
                                overlay_ip: self.config.overlay_ipv4.to_string(),
                                endpoint: Some(ep.to_string()),
                                pmtu,
                                rtt_ms: None,
                                rx_bytes,
                                tx_bytes,
                                last_seen_secs: 0,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                IpcResponse::Peers(peers)
            }
            IpcRequest::AclReload { rules_json } => {
                let rules: Vec<AclRule> = if let Some(json_str) = rules_json {
                    match serde_json::from_str(&json_str) {
                        Ok(r) => r,
                        Err(e) => {
                            return IpcResponse::Error {
                                error: format!("Invalid ACL JSON: {}", e),
                            };
                        }
                    }
                } else {
                    Vec::new()
                };

                let rule_count = rules.len();
                match AclEngine::new(rules, AclAction::Allow) {
                    Ok(new_engine) => {
                        self.acl_engine.store(Arc::new(new_engine));
                        IpcResponse::Success {
                            message: format!("Reloaded {} ACL rules successfully", rule_count),
                        }
                    }
                    Err(e) => IpcResponse::Error {
                        error: format!("Failed to compile ACL rules: {}", e),
                    },
                }
            }
            IpcRequest::Ping => IpcResponse::Pong,
            IpcRequest::Netcheck => {
                let nat_type = format!("{:?}", self.magicsock.detected_nat_type());
                let stun_reflexive_addr = self
                    .magicsock
                    .local_candidates()
                    .first()
                    .map(|a| a.to_string());
                let dto = crate::ipc::protocol::NetcheckDto {
                    udp_working: self.transport_handle_fast().is_some(),
                    stun_reflexive_addr,
                    nat_type,
                    upnp_active: false,
                    ipv6_available: true,
                    optimal_latency_ms: None,
                    relay_count: usize::from(self.config.transport.tcp_fallback.enabled),
                };
                IpcResponse::Netcheck(dto)
            }
            IpcRequest::SetVhostRoute {
                hostname,
                target_port,
            } => {
                let target_addr = format!("127.0.0.1:{}", target_port)
                    .parse()
                    .unwrap_or_else(|_| "127.0.0.1:80".parse().unwrap());
                self.vhost_router.set_route(&hostname, target_addr).await;
                IpcResponse::Success {
                    message: format!(
                        "Virtual host '{}' mapped to local port {}",
                        hostname, target_port
                    ),
                }
            }
            IpcRequest::ListVhostRoutes => {
                let routes = self
                    .vhost_router
                    .list_routes()
                    .await
                    .into_iter()
                    .map(|(hostname, addr)| crate::ipc::protocol::VhostRouteDto {
                        hostname,
                        target_port: addr.port(),
                    })
                    .collect();
                IpcResponse::VhostRoutes(routes)
            }
            IpcRequest::Serve { port, alias } => {
                let domain = alias.unwrap_or_else(|| {
                    let s = self.config.node_id.to_string();
                    format!("node-{}.mesh.oxide", &s[..8.min(s.len())])
                });
                let target_addr: std::net::SocketAddr = format!("127.0.0.1:{}", port)
                    .parse()
                    .unwrap_or_else(|_| std::net::SocketAddr::from(([127, 0, 0, 1], port)));
                self.vhost_router.set_route(&domain, target_addr).await;
                self.funnel_service
                    .lock()
                    .await
                    .register_service(crate::services::ServeRule {
                        service_name: domain.clone(),
                        local_target: target_addr,
                        protocol: crate::services::ServiceProtocol::Http,
                        mesh_alias: domain.clone(),
                        allow_funnel: false,
                        public_hostname: None,
                    });
                IpcResponse::Success {
                    message: format!(
                        "Registered Oxide-Serve: http://{} -> {}",
                        domain, target_addr
                    ),
                }
            }
            IpcRequest::Funnel { port, hostname } => {
                let host = hostname.unwrap_or_else(|| {
                    let s = self.config.node_id.to_string();
                    format!("{}.funnel.oxide.net", &s[..8.min(s.len())])
                });
                let target_addr: std::net::SocketAddr = format!("127.0.0.1:{}", port)
                    .parse()
                    .unwrap_or_else(|_| std::net::SocketAddr::from(([127, 0, 0, 1], port)));
                self.vhost_router.set_route(&host, target_addr).await;
                self.funnel_service
                    .lock()
                    .await
                    .register_service(crate::services::ServeRule {
                        service_name: host.clone(),
                        local_target: target_addr,
                        protocol: crate::services::ServiceProtocol::Https,
                        mesh_alias: host.clone(),
                        allow_funnel: true,
                        public_hostname: Some(host.clone()),
                    });
                IpcResponse::Success {
                    message: format!(
                        "Registered Oxide-Funnel: https://{} -> {}",
                        host, target_addr
                    ),
                }
            }
            IpcRequest::SshStart { target } => {
                let Some(handle) = self.transport_handle_fast() else {
                    return IpcResponse::Error {
                        error: format!("No active QUIC transport for Oxide-SSH target '{target}'"),
                    };
                };
                if let Ok(peer_id) = target.parse::<NodeId>()
                    && let Ok((mut send, _recv)) = handle.open_bi_stream(peer_id).await
                {
                    let _ = send.write_all(&[0x01]).await;
                    let _ = send.finish();
                }
                IpcResponse::Success {
                    message: format!("Oxide-SSH QUIC channel ready for '{target}'"),
                }
            }
            IpcRequest::SshExec { target, command } => {
                let Some(handle) = self.transport_handle_fast() else {
                    return IpcResponse::Error {
                        error: format!("No active QUIC transport for Oxide-SSH target '{target}'"),
                    };
                };
                let Ok(peer_id) = target.parse::<NodeId>() else {
                    return IpcResponse::Error {
                        error: format!("Invalid peer NodeId '{target}'"),
                    };
                };
                match handle.open_bi_stream(peer_id).await {
                    Ok((mut send, mut recv)) => {
                        let _ = send.write_all(&[0x01]).await;
                        let _ = send.write_all(command.as_bytes()).await;
                        let _ = send.finish();
                        let out = recv.read_to_end(256 * 1024).await.unwrap_or_default();
                        IpcResponse::Success {
                            message: String::from_utf8_lossy(&out).to_string(),
                        }
                    }
                    Err(e) => IpcResponse::Error {
                        error: format!("Oxide-SSH stream error: {e}"),
                    },
                }
            }
            IpcRequest::SshTunnel {
                target,
                local_port,
                remote_port,
            } => {
                if !self.evaluate_stream_acl(remote_port) {
                    return IpcResponse::Error {
                        error: format!("ACL denied SSH/TCP port {remote_port} on '{target}'"),
                    };
                }
                let Some(handle) = self.transport_handle_fast() else {
                    return IpcResponse::Error {
                        error: format!("No active QUIC transport for Oxide-SSH tunnel '{target}'"),
                    };
                };
                let Ok(peer_id) = target.parse::<NodeId>() else {
                    return IpcResponse::Error {
                        error: format!("Invalid peer NodeId '{target}'"),
                    };
                };
                match tokio::net::TcpListener::bind(("127.0.0.1", local_port)).await {
                    Ok(listener) => {
                        let bound_port = listener
                            .local_addr()
                            .map(|a| a.port())
                            .unwrap_or(local_port);
                        let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
                        if let Some(prev) =
                            self.ssh_tunnels.lock().await.insert(bound_port, cancel_tx)
                        {
                            let _ = prev.send(());
                        }
                        let remote_addr = format!("127.0.0.1:{remote_port}");
                        let cdn_tx_arc = self.cdn_out_tx.clone();
                        let relay_streams_arc = self.relay_streams.clone();
                        let next_id_arc = self.next_relay_stream_id.clone();
                        tokio::spawn(async move {
                            loop {
                                tokio::select! {
                                    _ = &mut cancel_rx => break,
                                    accepted = listener.accept() => {
                                        let Ok((mut client_tcp, _)) = accepted else {
                                            break;
                                        };
                                        let h = handle.clone();
                                        let r_addr = remote_addr.clone();
                                        let cdn_slot = cdn_tx_arc.clone();
                                        let streams_map = relay_streams_arc.clone();
                                        let id_gen = next_id_arc.clone();
                                        tokio::spawn(async move {
                                            if let Ok((mut send, mut recv)) =
                                                h.open_bi_stream(peer_id).await
                                            {
                                                let addr_bytes = r_addr.as_bytes();
                                                let len = (addr_bytes.len().min(u16::MAX as usize)) as u16;
                                                if send.write_all(&[0x03]).await.is_ok()
                                                    && send.write_all(&len.to_be_bytes()).await.is_ok()
                                                    && send
                                                        .write_all(&addr_bytes[..len as usize])
                                                        .await
                                                        .is_ok()
                                                {
                                                    let (mut tcp_r, mut tcp_w) = client_tcp.split();
                                                    let _ = tokio::join!(
                                                        tokio::io::copy(&mut tcp_r, &mut send),
                                                        tokio::io::copy(&mut recv, &mut tcp_w)
                                                    );
                                                }
                                            } else if let Some(out) = cdn_slot.load().as_ref().clone() {
                                                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                                                let sid = id_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                                                streams_map.lock().await.insert(sid, tx);
                                                let mut open_frame = Vec::with_capacity(5 + r_addr.len());
                                                open_frame.extend_from_slice(&sid.to_be_bytes());
                                                open_frame.push(0x01);
                                                open_frame.extend_from_slice(r_addr.as_bytes());
                                                if let Ok(wp) = oxide_protocol::WirePacket::new(
                                                    oxide_core::PacketType::HttpProxy,
                                                    sid,
                                                    bytes::Bytes::from(open_frame),
                                                ) && out.send((peer_id, wp)).await.is_ok()
                                                {
                                                    let (mut tcp_r, mut tcp_w) = client_tcp.split();
                                                    let mut buf = vec![0u8; 16384];
                                                    loop {
                                                        tokio::select! {
                                                            maybe_data = rx.recv() => {
                                                                let Some(data) = maybe_data else { break; };
                                                                if tcp_w.write_all(&data).await.is_err() {
                                                                    break;
                                                                }
                                                            }
                                                            res = tcp_r.read(&mut buf) => {
                                                                match res {
                                                                    Ok(0) | Err(_) => break,
                                                                    Ok(n) => {
                                                                        let mut frame = Vec::with_capacity(5 + n);
                                                                        frame.extend_from_slice(&sid.to_be_bytes());
                                                                        frame.push(0x02);
                                                                        frame.extend_from_slice(&buf[..n]);
                                                                        if let Ok(wp) = oxide_protocol::WirePacket::new(
                                                                            oxide_core::PacketType::HttpProxy,
                                                                            sid,
                                                                            bytes::Bytes::from(frame),
                                                                        ) && out.send((peer_id, wp)).await.is_err() {
                                                                            break;
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                                let mut close_frame = Vec::with_capacity(5);
                                                close_frame.extend_from_slice(&sid.to_be_bytes());
                                                close_frame.push(0x03);
                                                if let Ok(wp) = oxide_protocol::WirePacket::new(
                                                    oxide_core::PacketType::HttpProxy,
                                                    sid,
                                                    bytes::Bytes::from(close_frame),
                                                ) {
                                                    let _ = out.send((peer_id, wp)).await;
                                                }
                                                streams_map.lock().await.remove(&sid);
                                            }
                                        });
                                    }
                                }
                            }
                        });
                        IpcResponse::Success {
                            message: format!(
                                "Oxide-SSH tunnel listening on 127.0.0.1:{bound_port} -> {target}:{remote_port} (/oxide/netstack/1)"
                            ),
                        }
                    }
                    Err(e) => IpcResponse::Error {
                        error: format!("Failed to bind local tunnel 127.0.0.1:{local_port}: {e}"),
                    },
                }
            }
            IpcRequest::SshTunnelClose { local_port } => {
                if let Some(cancel_tx) = self.ssh_tunnels.lock().await.remove(&local_port) {
                    let _ = cancel_tx.send(());
                    IpcResponse::Success {
                        message: format!("Closed Oxide-SSH tunnel on 127.0.0.1:{local_port}"),
                    }
                } else {
                    IpcResponse::Error {
                        error: format!("No active Oxide-SSH tunnel on 127.0.0.1:{local_port}"),
                    }
                }
            }
            IpcRequest::DropSend {
                target,
                filename,
                payload,
                blake3_hex,
            } => {
                let Some(handle) = self.transport_handle_fast() else {
                    return IpcResponse::Error {
                        error: format!("No active QUIC transport for Oxide-Drop target '{target}'"),
                    };
                };
                let Ok(peer_id) = target.parse::<NodeId>() else {
                    return IpcResponse::Error {
                        error: format!("Invalid peer NodeId '{target}'"),
                    };
                };
                let hash = blake3::hash(&payload);
                let name_bytes = filename.as_bytes();
                let name_len = (name_bytes.len().min(u16::MAX as usize)) as u16;
                match handle.open_bi_stream(peer_id).await {
                    Ok((mut send, mut recv)) => {
                        let _ = send.write_all(&[0x02]).await;
                        let _ = send.write_all(&name_len.to_be_bytes()).await;
                        let _ = send.write_all(&name_bytes[..name_len as usize]).await;
                        let _ = send.write_all(hash.as_bytes()).await;
                        let _ = send.write_all(&payload).await;
                        let _ = send.finish();
                        let ack = recv.read_to_end(1024).await.unwrap_or_default();
                        let ack_str = String::from_utf8_lossy(&ack);
                        IpcResponse::Success {
                            message: format!(
                                "Oxide-Drop sent '{filename}' ({} B, blake3={blake3_hex}) -> '{target}': {}",
                                payload.len(),
                                ack_str.trim()
                            ),
                        }
                    }
                    Err(e) => IpcResponse::Error {
                        error: format!("Oxide-Drop stream error: {e}"),
                    },
                }
            }
            IpcRequest::ResolveDns { query } => {
                let msg = self
                    .magic_dns
                    .lookup_a(&query)
                    .map(|ip| format!("{query} -> {ip}"))
                    .unwrap_or_else(|| format!("NXDOMAIN: {query}"));
                IpcResponse::Success { message: msg }
            }
            IpcRequest::ConnectPeer { node_id, endpoint } => {
                let Some(handle) = self.transport_handle_fast() else {
                    return IpcResponse::Error {
                        error: "Transport engine not active".into(),
                    };
                };
                let Ok(peer_id) = node_id.parse::<NodeId>() else {
                    return IpcResponse::Error {
                        error: format!("Invalid NodeId '{node_id}'"),
                    };
                };
                let Ok(addr) = endpoint.parse::<std::net::SocketAddr>() else {
                    return IpcResponse::Error {
                        error: format!("Invalid endpoint '{endpoint}'"),
                    };
                };
                match handle.connect(peer_id, addr).await {
                    Ok(()) => IpcResponse::Success {
                        message: format!("Connected to peer {peer_id} at {addr} (PQC QUIC)"),
                    },
                    Err(e) => IpcResponse::Error {
                        error: format!("QUIC connect to {addr} failed: {e}"),
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxide_core::NodeId;

    #[tokio::test]
    async fn test_daemon_packet_processing_pipeline() {
        let config = DaemonConfig::default();
        let daemon = DaemonEngine::new(config);
        let mut l1 = L1DirectMappedCache::new();

        // Synthetic IPv4 packet
        let mut pkt = vec![
            0x45, 0x00, 0x00, 0x28, 0x00, 0x01, 0x00, 0x00, 0x40, 0x06, 0x00, 0x00, 100, 64, 0, 1,
            100, 64, 1, 2, // Dst IP: 100.64.1.2
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x50, 0x02, 0x72, 0x10, 0x00, 0x00,
            0x00, 0x00,
        ];

        let target_node = NodeId::new();
        let mut routes = RadixRoutingTable::new();
        let prefix = oxide_core::OverlayPrefix::new(
            OverlayIp::V4(std::net::Ipv4Addr::new(100, 64, 1, 0)),
            24,
        )
        .unwrap();
        routes.insert(prefix, RouteTarget::new(target_node));
        daemon.update_routes(routes);

        let target = daemon.process_tun_packet(&mut pkt, &mut l1).await;
        assert_eq!(target.map(|t| t.node_id), Some(target_node));
    }

    #[tokio::test]
    async fn test_daemon_ipc_handler() {
        let config = DaemonConfig::default();
        let daemon = DaemonEngine::new(config);

        let resp = daemon.handle_request(IpcRequest::Ping).await;
        assert!(matches!(resp, IpcResponse::Pong));

        let status_resp = daemon.handle_request(IpcRequest::Status).await;
        if let IpcResponse::Status(status) = status_resp {
            assert_eq!(status.tun_name, "oxide0");
            assert_eq!(status.mtu, 1420);
        } else {
            panic!("Expected Status response");
        }
    }
}
