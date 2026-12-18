//! Rootless userspace SOCKS5 & HTTP CONNECT network proxy engine

use arc_swap::ArcSwap;
use oxide_acl::rules::{AclDirection, AclEngine, AclResult, PacketMeta, Protocol};
use oxide_core::OverlayIp;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// SOCKS5 protocol constants (RFC 1928)
pub const SOCKS5_VERSION: u8 = 0x05;
pub const SOCKS5_AUTH_NONE: u8 = 0x00;
pub const SOCKS5_CMD_CONNECT: u8 = 0x01;
pub const SOCKS5_CMD_UDP_ASSOCIATE: u8 = 0x03;
pub const SOCKS5_REPLY_SUCCESS: u8 = 0x00;
pub const SOCKS5_REPLY_FAILURE: u8 = 0x01;
pub const SOCKS5_REPLY_COMMAND_NOT_SUPPORTED: u8 = 0x07;
pub const SOCKS5_ATYP_IPV4: u8 = 0x01;
pub const SOCKS5_ATYP_DOMAIN: u8 = 0x03;
pub const SOCKS5_ATYP_IPV6: u8 = 0x04;

/// Client command requested in SOCKS5 header
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Socks5Command {
    Connect(TargetAddress),
    UdpAssociate(TargetAddress),
}

/// Target address requested by SOCKS5 client
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetAddress {
    Ip(SocketAddr),
    Domain(String, u16),
}

/// Userspace Netstack Proxy Configuration
#[derive(Debug, Clone)]
pub struct NetstackConfig {
    pub bind_addr: SocketAddr,
    pub enabled: bool,
}

impl Default for NetstackConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:1055".parse().unwrap(),
            enabled: true,
        }
    }
}

/// Statistics for userspace netstack proxy
#[derive(Debug, Default)]
pub struct NetstackStats {
    pub active_connections: AtomicU64,
    pub total_connections_handled: AtomicU64,
    pub bytes_rx: AtomicU64,
    pub bytes_tx: AtomicU64,
}

/// Rootless Userspace SOCKS5 and HTTP CONNECT Netstack Engine
pub struct UserspaceNetstackServer {
    config: NetstackConfig,
    stats: Arc<NetstackStats>,
    is_running: Arc<AtomicBool>,
    acl_engine: Option<Arc<ArcSwap<AclEngine>>>,
    mesh_udp_tx: Option<tokio::sync::mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
}

impl UserspaceNetstackServer {
    pub fn new(config: NetstackConfig) -> Self {
        Self {
            config,
            stats: Arc::new(NetstackStats::default()),
            is_running: Arc::new(AtomicBool::new(false)),
            acl_engine: None,
            mesh_udp_tx: None,
        }
    }

    pub fn with_acl(mut self, acl_engine: Arc<ArcSwap<AclEngine>>) -> Self {
        self.acl_engine = Some(acl_engine);
        self
    }

    pub fn with_mesh_udp(
        mut self,
        mesh_udp_tx: tokio::sync::mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>,
    ) -> Self {
        self.mesh_udp_tx = Some(mesh_udp_tx);
        self
    }

    #[inline]
    pub fn is_overlay_addr(sa: &SocketAddr) -> bool {
        match sa {
            SocketAddr::V4(v4) => {
                let o = v4.ip().octets();
                o[0] == 100 && (o[1] & 0xC0) == 64
            }
            SocketAddr::V6(v6) => v6.ip().segments()[0] == 0xfd7a,
        }
    }

    /// Parse SOCKS5 initial greeting handshake
    pub async fn handle_socks5_greeting(stream: &mut TcpStream) -> Result<(), String> {
        let mut header = [0u8; 2];
        stream
            .read_exact(&mut header)
            .await
            .map_err(|e| format!("Failed to read greeting: {}", e))?;

        if header[0] != SOCKS5_VERSION {
            return Err(format!("Unsupported SOCKS version: {}", header[0]));
        }

        let num_methods = header[1] as usize;
        let mut methods = vec![0u8; num_methods];
        stream
            .read_exact(&mut methods)
            .await
            .map_err(|e| format!("Failed to read methods: {}", e))?;

        if !methods.contains(&SOCKS5_AUTH_NONE) {
            stream.write_all(&[SOCKS5_VERSION, 0xFF]).await.ok();
            return Err("No acceptable auth methods".into());
        }

        // Reply: Version 5, Method 0 (No authentication required)
        stream
            .write_all(&[SOCKS5_VERSION, SOCKS5_AUTH_NONE])
            .await
            .map_err(|e| format!("Failed to write greeting reply: {}", e))?;

        Ok(())
    }

    /// Parse SOCKS5 connection request and extract target destination (with dynamic UDP bind when `UDP ASSOCIATE`).
    pub async fn handle_socks5_request(stream: &mut TcpStream) -> Result<Socks5Command, String> {
        let (cmd, _udp) = Self::handle_socks5_request_with_udp(stream).await?;
        Ok(cmd)
    }

    /// Parse SOCKS5 connection request, binding an ephemeral per-session UDP socket for `UDP ASSOCIATE`.
    pub async fn handle_socks5_request_with_udp(
        stream: &mut TcpStream,
    ) -> Result<(Socks5Command, Option<tokio::net::UdpSocket>), String> {
        let mut req_header = [0u8; 4];
        stream
            .read_exact(&mut req_header)
            .await
            .map_err(|e| format!("Failed to read request: {}", e))?;

        if req_header[0] != SOCKS5_VERSION {
            return Err("Invalid SOCKS version in request".into());
        }

        let cmd = req_header[1];
        if cmd != SOCKS5_CMD_CONNECT && cmd != SOCKS5_CMD_UDP_ASSOCIATE {
            let reply = [
                SOCKS5_VERSION,
                SOCKS5_REPLY_COMMAND_NOT_SUPPORTED,
                0x00,
                SOCKS5_ATYP_IPV4,
                0,
                0,
                0,
                0,
                0,
                0,
            ];
            stream.write_all(&reply).await.ok();
            return Err(format!("Unsupported command: 0x{:02X}", cmd));
        }

        let target = match req_header[3] {
            SOCKS5_ATYP_IPV4 => {
                let mut ip_bytes = [0u8; 4];
                let mut port_bytes = [0u8; 2];
                stream
                    .read_exact(&mut ip_bytes)
                    .await
                    .map_err(|e| format!("Failed to read IPv4: {}", e))?;
                stream
                    .read_exact(&mut port_bytes)
                    .await
                    .map_err(|e| format!("Failed to read port: {}", e))?;

                let ip = Ipv4Addr::from(ip_bytes);
                let port = u16::from_be_bytes(port_bytes);
                TargetAddress::Ip(SocketAddr::V4(SocketAddrV4::new(ip, port)))
            }
            SOCKS5_ATYP_DOMAIN => {
                let mut len_byte = [0u8; 1];
                stream
                    .read_exact(&mut len_byte)
                    .await
                    .map_err(|e| format!("Failed to read domain len: {}", e))?;
                let domain_len = len_byte[0] as usize;
                let mut domain_bytes = vec![0u8; domain_len];
                stream
                    .read_exact(&mut domain_bytes)
                    .await
                    .map_err(|e| format!("Failed to read domain: {}", e))?;
                let mut port_bytes = [0u8; 2];
                stream
                    .read_exact(&mut port_bytes)
                    .await
                    .map_err(|e| format!("Failed to read port: {}", e))?;

                let domain = String::from_utf8_lossy(&domain_bytes).to_string();
                let port = u16::from_be_bytes(port_bytes);
                TargetAddress::Domain(domain, port)
            }
            SOCKS5_ATYP_IPV6 => {
                let mut ip_bytes = [0u8; 16];
                let mut port_bytes = [0u8; 2];
                stream
                    .read_exact(&mut ip_bytes)
                    .await
                    .map_err(|e| format!("Failed to read IPv6: {}", e))?;
                stream
                    .read_exact(&mut port_bytes)
                    .await
                    .map_err(|e| format!("Failed to read port: {}", e))?;

                let ip = Ipv6Addr::from(ip_bytes);
                let port = u16::from_be_bytes(port_bytes);
                TargetAddress::Ip(SocketAddr::new(ip.into(), port))
            }
            atyp => return Err(format!("Unsupported address type: {}", atyp)),
        };

        let (udp_sock, bind_port_bytes) = if cmd == SOCKS5_CMD_UDP_ASSOCIATE {
            let sock = tokio::net::UdpSocket::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("Failed to bind UDP associate socket: {e}"))?;
            let port = sock
                .local_addr()
                .map(|a| a.port())
                .map_err(|e| format!("Failed to read bound UDP port: {e}"))?;
            (Some(sock), port.to_be_bytes())
        } else {
            (None, 1055u16.to_be_bytes())
        };

        // Send success reply with actual bound port
        let reply = [
            SOCKS5_VERSION,
            SOCKS5_REPLY_SUCCESS,
            0x00,
            SOCKS5_ATYP_IPV4,
            127,
            0,
            0,
            1,
            bind_port_bytes[0],
            bind_port_bytes[1],
        ];
        stream
            .write_all(&reply)
            .await
            .map_err(|e| format!("Failed to write request reply: {}", e))?;

        if cmd == SOCKS5_CMD_UDP_ASSOCIATE {
            Ok((Socks5Command::UdpAssociate(target), udp_sock))
        } else {
            Ok((Socks5Command::Connect(target), None))
        }
    }

    /// Proxy bidirectional traffic between two TCP streams
    pub async fn proxy_bidirectional(
        mut client: TcpStream,
        mut remote: TcpStream,
        stats: Arc<NetstackStats>,
    ) {
        stats.active_connections.fetch_add(1, Ordering::Relaxed);
        stats
            .total_connections_handled
            .fetch_add(1, Ordering::Relaxed);

        let (mut client_read, mut client_write) = client.split();
        let (mut remote_read, mut remote_write) = remote.split();

        let client_to_remote = tokio::io::copy(&mut client_read, &mut remote_write);
        let remote_to_client = tokio::io::copy(&mut remote_read, &mut client_write);

        let _ = tokio::select! {
            r = client_to_remote => r,
            r = remote_to_client => r,
        };

        stats.active_connections.fetch_sub(1, Ordering::Relaxed);
    }

    /// Start listening on configured SOCKS5 proxy port and accept incoming connections
    pub async fn start_listener(self: Arc<Self>) -> Result<(), String> {
        let listener = tokio::net::TcpListener::bind(self.config.bind_addr)
            .await
            .map_err(|e| {
                format!(
                    "Failed to bind SOCKS5 listener to {}: {}",
                    self.config.bind_addr, e
                )
            })?;

        self.is_running.store(true, Ordering::Relaxed);
        let server = self.clone();

        tokio::spawn(async move {
            while server.is_running.load(Ordering::Relaxed) {
                match listener.accept().await {
                    Ok((mut client, _peer_addr)) => {
                        let stats = server.stats.clone();
                        let acl = server.acl_engine.clone();
                        let mesh_udp = server.mesh_udp_tx.clone();
                        tokio::spawn(async move {
                            if let Ok(()) = Self::handle_socks5_greeting(&mut client).await
                                && let Ok((cmd, udp_sock)) =
                                    Self::handle_socks5_request_with_udp(&mut client).await
                            {
                                match cmd {
                                    Socks5Command::Connect(target) => {
                                        let dst_port = match &target {
                                            TargetAddress::Ip(sa) => sa.port(),
                                            TargetAddress::Domain(_, port) => *port,
                                        };
                                        if let Some(ref acl_engine) = acl
                                            && !Self::evaluate_port_acl(
                                                acl_engine,
                                                dst_port,
                                                Protocol::Tcp,
                                            )
                                        {
                                            return;
                                        }
                                        let target_addr_res = match target {
                                            TargetAddress::Ip(sa) => Ok(sa),
                                            TargetAddress::Domain(dom, port) => {
                                                tokio::net::lookup_host(format!("{}:{}", dom, port))
                                                    .await
                                                    .map_err(|e| e.to_string())
                                                    .and_then(|mut iter| {
                                                        iter.next().ok_or_else(|| {
                                                            "DNS lookup yielded 0 addrs".to_string()
                                                        })
                                                    })
                                            }
                                        };

                                        if let Ok(addr) = target_addr_res
                                            && let Ok(remote) = TcpStream::connect(addr).await
                                        {
                                            Self::proxy_bidirectional(client, remote, stats).await;
                                        }
                                    }
                                    Socks5Command::UdpAssociate(_client_assoc_addr) => {
                                        if let Some(local_sock) = udp_sock {
                                            Self::run_udp_associate_relay(
                                                client, local_sock, acl, mesh_udp, stats,
                                            )
                                            .await;
                                        }
                                    }
                                }
                            }
                        });
                    }
                    Err(e) => {
                        tracing::warn!("SOCKS5 listener accept error: {}", e);
                    }
                }
            }
        });

        Ok(())
    }

    /// Parse an RFC 1928 SOCKS5 UDP request datagram header (`RSV(2) | FRAG(1) | ATYP(1) | DST.ADDR | DST.PORT | DATA`).
    pub fn parse_socks5_udp_datagram(pkt: &[u8]) -> Option<(TargetAddress, &[u8])> {
        if pkt.len() < 4 || pkt[2] != 0x00 {
            return None; // Fragmented UDP datagrams (FRAG != 0) are dropped per RFC 1928
        }
        match pkt[3] {
            SOCKS5_ATYP_IPV4 if pkt.len() >= 10 => {
                let ip = Ipv4Addr::new(pkt[4], pkt[5], pkt[6], pkt[7]);
                let port = u16::from_be_bytes([pkt[8], pkt[9]]);
                Some((
                    TargetAddress::Ip(SocketAddr::V4(SocketAddrV4::new(ip, port))),
                    &pkt[10..],
                ))
            }
            SOCKS5_ATYP_DOMAIN if pkt.len() >= 5 => {
                let dlen = pkt[4] as usize;
                if pkt.len() < 5 + dlen + 2 {
                    return None;
                }
                let domain = String::from_utf8_lossy(&pkt[5..5 + dlen]).to_string();
                let port = u16::from_be_bytes([pkt[5 + dlen], pkt[5 + dlen + 1]]);
                Some((TargetAddress::Domain(domain, port), &pkt[5 + dlen + 2..]))
            }
            SOCKS5_ATYP_IPV6 if pkt.len() >= 22 => {
                let mut ip_bytes = [0u8; 16];
                ip_bytes.copy_from_slice(&pkt[4..20]);
                let port = u16::from_be_bytes([pkt[20], pkt[21]]);
                Some((
                    TargetAddress::Ip(SocketAddr::new(Ipv6Addr::from(ip_bytes).into(), port)),
                    &pkt[22..],
                ))
            }
            _ => None,
        }
    }

    /// Encode an RFC 1928 SOCKS5 UDP response datagram for returning remote UDP payloads to the client.
    pub fn encode_socks5_udp_datagram(src: SocketAddr, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(22 + payload.len());
        out.extend_from_slice(&[0x00, 0x00, 0x00]); // RSV=0, FRAG=0
        match src {
            SocketAddr::V4(v4) => {
                out.push(SOCKS5_ATYP_IPV4);
                out.extend_from_slice(&v4.ip().octets());
                out.extend_from_slice(&v4.port().to_be_bytes());
            }
            SocketAddr::V6(v6) => {
                out.push(SOCKS5_ATYP_IPV6);
                out.extend_from_slice(&v6.ip().octets());
                out.extend_from_slice(&v6.port().to_be_bytes());
            }
        }
        out.extend_from_slice(payload);
        out
    }

    fn evaluate_port_acl(
        acl_engine: &ArcSwap<AclEngine>,
        dst_port: u16,
        protocol: Protocol,
    ) -> bool {
        let meta = PacketMeta {
            src_ip: OverlayIp::V4(Ipv4Addr::new(100, 64, 0, 1)),
            dst_ip: OverlayIp::V4(Ipv4Addr::new(100, 64, 0, 1)),
            src_identity: None,
            protocol,
            src_port: 0,
            dst_port,
            direction: AclDirection::Egress,
        };
        acl_engine.load().evaluate(&meta) != AclResult::Deny
    }

    /// Relay RFC 1928 UDP datagrams for WebRTC / rootless UDP traffic until the TCP control stream closes.
    pub async fn run_udp_associate_relay(
        mut client: TcpStream,
        local_sock: tokio::net::UdpSocket,
        acl_engine: Option<Arc<ArcSwap<AclEngine>>>,
        mesh_udp_tx: Option<tokio::sync::mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        stats: Arc<NetstackStats>,
    ) {
        let Ok(outbound_sock) = tokio::net::UdpSocket::bind("0.0.0.0:0").await else {
            return;
        };
        stats.active_connections.fetch_add(1, Ordering::Relaxed);
        stats
            .total_connections_handled
            .fetch_add(1, Ordering::Relaxed);

        let mut client_udp_addr: Option<SocketAddr> = None;
        let mut in_buf = vec![0u8; 65535];
        let mut out_buf = vec![0u8; 65535];
        let mut tcp_eof = [0u8; 1];

        loop {
            tokio::select! {
                res = client.read(&mut tcp_eof) => {
                    if matches!(res, Ok(0) | Err(_)) {
                        break;
                    }
                }
                res = local_sock.recv_from(&mut in_buf) => {
                    if let Ok((n, src)) = res {
                        client_udp_addr = Some(src);
                        if let Some((target, payload)) = Self::parse_socks5_udp_datagram(&in_buf[..n]) {
                            let dst_port = match &target {
                                TargetAddress::Ip(sa) => sa.port(),
                                TargetAddress::Domain(_, port) => *port,
                            };
                            if let Some(ref acl) = acl_engine
                                && !Self::evaluate_port_acl(acl, dst_port, Protocol::Udp)
                            {
                                continue;
                            }
                            let dest = match target {
                                TargetAddress::Ip(sa) => Some(sa),
                                TargetAddress::Domain(dom, port) => tokio::net::lookup_host(format!("{dom}:{port}"))
                                    .await
                                    .ok()
                                    .and_then(|mut it| it.next()),
                            };
                            if let Some(sa) = dest {
                                if Self::is_overlay_addr(&sa)
                                    && let Some(ref tx) = mesh_udp_tx
                                {
                                    let _ = tx.send((sa, payload.to_vec()));
                                } else {
                                    let _ = outbound_sock.send_to(payload, sa).await;
                                }
                            }
                        }
                    }
                }
                res = outbound_sock.recv_from(&mut out_buf) => {
                    if let Ok((n, src)) = res
                        && let Some(client_addr) = client_udp_addr
                    {
                        let framed = Self::encode_socks5_udp_datagram(src, &out_buf[..n]);
                        let _ = local_sock.send_to(&framed, client_addr).await;
                    }
                }
            }
        }

        stats.active_connections.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn config(&self) -> &NetstackConfig {
        &self.config
    }

    pub fn stats(&self) -> &Arc<NetstackStats> {
        &self.stats
    }

    pub fn is_running(&self) -> bool {
        self.is_running.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_target_address_formatting() {
        let addr = TargetAddress::Domain("gateway.mesh.oxide".to_string(), 443);
        assert_eq!(
            addr,
            TargetAddress::Domain("gateway.mesh.oxide".to_string(), 443)
        );

        let ip_addr = TargetAddress::Ip("100.64.0.1:22".parse().unwrap());
        assert_eq!(ip_addr, TargetAddress::Ip("100.64.0.1:22".parse().unwrap()));
    }

    #[test]
    fn test_socks5_udp_datagram_roundtrip() {
        let remote: SocketAddr = "100.64.0.9:3478".parse().unwrap();
        let payload = b"STUN-BINDING-REQ";
        let framed = UserspaceNetstackServer::encode_socks5_udp_datagram(remote, payload);
        let (parsed_addr, parsed_payload) =
            UserspaceNetstackServer::parse_socks5_udp_datagram(&framed).expect("valid udp frame");
        assert_eq!(parsed_addr, TargetAddress::Ip(remote));
        assert_eq!(parsed_payload, payload);
    }

    #[tokio::test]
    async fn test_concurrent_udp_associate_distinct_bound_ports() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = listener.local_addr().unwrap();

        let srv_task = tokio::spawn(async move {
            let mut ports = Vec::new();
            for _ in 0..2 {
                let (mut srv_stream, _) = listener.accept().await.unwrap();
                UserspaceNetstackServer::handle_socks5_greeting(&mut srv_stream)
                    .await
                    .unwrap();
                let (cmd, udp_opt) =
                    UserspaceNetstackServer::handle_socks5_request_with_udp(&mut srv_stream)
                        .await
                        .unwrap();
                assert!(matches!(cmd, Socks5Command::UdpAssociate(_)));
                let sock = udp_opt.expect("bound UDP socket");
                ports.push(sock.local_addr().unwrap().port());
            }
            ports
        });

        let mut reply_ports = Vec::new();
        for _ in 0..2 {
            let mut cli = TcpStream::connect(server_addr).await.unwrap();
            cli.write_all(&[SOCKS5_VERSION, 1, SOCKS5_AUTH_NONE])
                .await
                .unwrap();
            let mut greet = [0u8; 2];
            cli.read_exact(&mut greet).await.unwrap();
            assert_eq!(greet, [SOCKS5_VERSION, SOCKS5_AUTH_NONE]);

            cli.write_all(&[
                SOCKS5_VERSION,
                SOCKS5_CMD_UDP_ASSOCIATE,
                0x00,
                SOCKS5_ATYP_IPV4,
                0,
                0,
                0,
                0,
                0,
                0,
            ])
            .await
            .unwrap();
            let mut rep = [0u8; 10];
            cli.read_exact(&mut rep).await.unwrap();
            assert_eq!(rep[1], SOCKS5_REPLY_SUCCESS);
            reply_ports.push(u16::from_be_bytes([rep[8], rep[9]]));
        }

        let srv_ports = srv_task.await.unwrap();
        assert_eq!(reply_ports, srv_ports);
        assert_ne!(reply_ports[0], 0);
        assert_ne!(reply_ports[0], reply_ports[1]);
    }
}
