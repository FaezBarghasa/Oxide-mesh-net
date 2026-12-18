//! QUIC transport engine for unreliable datagram transport

use crate::{
    arena::PeerAtomicCounters,
    config::{TransportConfig, make_client_config, make_server_config},
    error::{Result, TransportError},
};
use arc_swap::ArcSwap;
use bytes::Bytes;
use oxide_core::NodeId;
use oxide_protocol::WirePacket;
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{RwLock, broadcast, mpsc, oneshot},
    task::JoinHandle,
};
use tracing::{debug, info, warn};

/// Transport event types
#[derive(Debug, Clone)]
pub enum TransportEvent {
    /// New peer connected
    Connected {
        node_id: NodeId,
        endpoint: SocketAddr,
    },
    /// Peer disconnected
    Disconnected { node_id: NodeId, reason: String },
    /// Datagram received
    DatagramReceived { from: NodeId, packet: WirePacket },
    /// Stream opened
    StreamOpened { node_id: NodeId, stream_id: u64 },
    /// Stream data received
    StreamData {
        node_id: NodeId,
        stream_id: u64,
        data: Bytes,
        fin: bool,
    },
    /// Stream closed
    StreamClosed { node_id: NodeId, stream_id: u64 },
    /// Connection migrated (IP change)
    Migrated {
        node_id: NodeId,
        new_endpoint: SocketAddr,
    },
}

/// Lock-free per-peer datapath entry stored in `ArcSwap`
pub struct PeerDatapath {
    pub node_id: NodeId,
    pub connection: Connection,
    pub remote_endpoint: SocketAddr,
    pub counters: PeerAtomicCounters,
    pub fec_encoder: std::sync::Mutex<crate::fec::XorFecEncoder>,
}

pub type BiStreamSender = mpsc::UnboundedSender<(NodeId, SendStream, RecvStream)>;
pub type BiStreamReceiver = mpsc::UnboundedReceiver<(NodeId, SendStream, RecvStream)>;

/// Transport handle for lock-free zero-oneshot data-plane sending
#[derive(Clone)]
pub struct TransportHandle {
    event_tx: broadcast::Sender<TransportEvent>,
    command_tx: mpsc::UnboundedSender<TransportCommand>,
    datapath: Arc<ArcSwap<HashMap<NodeId, Arc<PeerDatapath>>>>,
    bi_stream_tx: Arc<ArcSwap<Option<BiStreamSender>>>,
}

/// Internal transport commands
enum TransportCommand {
    Connect {
        node_id: NodeId,
        endpoint: SocketAddr,
        response: oneshot::Sender<Result<()>>,
    },
    Disconnect {
        node_id: NodeId,
        response: oneshot::Sender<()>,
    },
    OpenStream {
        node_id: NodeId,
        response: oneshot::Sender<Result<SendStream>>,
    },
    GetStats {
        response: oneshot::Sender<TransportStats>,
    },
    Shutdown,
}

/// Transport statistics
#[derive(Debug, Clone, Default)]
pub struct TransportStats {
    pub active_connections: usize,
    pub total_connections: u64,
    pub datagrams_sent: u64,
    pub datagrams_received: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub streams_opened: u64,
    pub streams_closed: u64,
    pub connection_errors: u64,
}

/// Connection state
struct ConnectionState {
    connection: Connection,
    #[allow(dead_code)]
    node_id: NodeId,
    remote_endpoint: SocketAddr,
    last_activity: Instant,
    stats: ConnectionStats,
}

/// Per-connection statistics
#[derive(Default)]
struct ConnectionStats {
    datagrams_received: u64,
    bytes_received: u64,
}

/// Main transport engine
pub struct TransportEngine {
    config: TransportConfig,
    endpoint: Option<Endpoint>,
    connections: Arc<RwLock<HashMap<NodeId, ConnectionState>>>,
    endpoint_by_addr: Arc<RwLock<HashMap<SocketAddr, NodeId>>>,
    datapath: Arc<ArcSwap<HashMap<NodeId, Arc<PeerDatapath>>>>,
    event_tx: broadcast::Sender<TransportEvent>,
    command_rx: Option<mpsc::UnboundedReceiver<TransportCommand>>,
    stats: Arc<RwLock<TransportStats>>,
    bi_stream_tx: Arc<ArcSwap<Option<BiStreamSender>>>,
    _worker_handles: Vec<JoinHandle<()>>,
}

impl TransportEngine {
    /// Create a new transport engine
    pub fn new(config: TransportConfig) -> Result<(Self, TransportHandle)> {
        let (event_tx, _) = broadcast::channel(4096);
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let datapath = Arc::new(ArcSwap::from_pointee(HashMap::new()));
        let bi_stream_tx = Arc::new(ArcSwap::from_pointee(None));

        let engine = Self {
            config,
            endpoint: None,
            connections: Arc::new(RwLock::new(HashMap::new())),
            endpoint_by_addr: Arc::new(RwLock::new(HashMap::new())),
            datapath: datapath.clone(),
            event_tx: event_tx.clone(),
            command_rx: Some(command_rx),
            stats: Arc::new(RwLock::new(TransportStats::default())),
            bi_stream_tx: bi_stream_tx.clone(),
            _worker_handles: Vec::new(),
        };

        let handle = TransportHandle {
            event_tx,
            command_tx,
            datapath,
            bi_stream_tx,
        };

        Ok((engine, handle))
    }

    fn publish_datapath_insert(
        datapath: &ArcSwap<HashMap<NodeId, Arc<PeerDatapath>>>,
        node_id: NodeId,
        connection: Connection,
        remote_endpoint: SocketAddr,
    ) {
        let mut next = (**datapath.load()).clone();
        next.insert(
            node_id,
            Arc::new(PeerDatapath {
                node_id,
                connection,
                remote_endpoint,
                counters: PeerAtomicCounters::new(1420),
                fec_encoder: std::sync::Mutex::new(crate::fec::XorFecEncoder::new(
                    crate::fec::FEC_BLOCK_SIZE as u8,
                )),
            }),
        );
        datapath.store(Arc::new(next));
    }

    fn publish_datapath_remove(
        datapath: &ArcSwap<HashMap<NodeId, Arc<PeerDatapath>>>,
        node_id: &NodeId,
    ) {
        let mut next = (**datapath.load()).clone();
        next.remove(node_id);
        datapath.store(Arc::new(next));
    }

    /// Start the transport engine
    pub async fn start(&mut self) -> Result<()> {
        let client_config = make_client_config(&self.config)?;
        let mut endpoint = if self.config.server_cert.is_some() {
            let server_config = make_server_config(&self.config)?;
            Endpoint::server(server_config, self.config.bind_addrs[0])?
        } else {
            Endpoint::client(self.config.bind_addrs[0])?
        };
        endpoint.set_default_client_config(client_config);

        self.endpoint = Some(endpoint.clone());

        let command_rx = self
            .command_rx
            .take()
            .ok_or_else(|| TransportError::Internal("TransportEngine already started".into()))?;

        // Start command processor
        let connections = self.connections.clone();
        let endpoint_by_addr = self.endpoint_by_addr.clone();
        let datapath = self.datapath.clone();
        let stats = self.stats.clone();
        let event_tx = self.event_tx.clone();
        let endpoint_clone = endpoint.clone();
        let config = self.config.clone();

        let worker = tokio::spawn(async move {
            Self::command_processor(
                connections,
                endpoint_by_addr,
                datapath,
                stats,
                event_tx,
                endpoint_clone,
                config,
                command_rx,
            )
            .await;
        });

        self._worker_handles.push(worker);

        // Start connection monitor
        let connections = self.connections.clone();
        let endpoint_by_addr = self.endpoint_by_addr.clone();
        let event_tx = self.event_tx.clone();
        let idle_timeout = self.config.idle_timeout;

        let monitor = tokio::spawn(async move {
            Self::connection_monitor(connections, endpoint_by_addr, event_tx, idle_timeout).await;
        });

        self._worker_handles.push(monitor);

        // Accept incoming connections if server
        if self.config.server_cert.is_some() {
            let connections = self.connections.clone();
            let endpoint_by_addr = self.endpoint_by_addr.clone();
            let datapath = self.datapath.clone();
            let stats = self.stats.clone();
            let event_tx = self.event_tx.clone();
            let bi_stream_tx = self.bi_stream_tx.clone();
            let endpoint_in = endpoint.clone();

            let accept_worker = tokio::spawn(async move {
                while let Some(incoming) = endpoint_in.accept().await {
                    let connections = connections.clone();
                    let endpoint_by_addr = endpoint_by_addr.clone();
                    let datapath = datapath.clone();
                    let stats = stats.clone();
                    let event_tx = event_tx.clone();
                    let bi_stream_tx = bi_stream_tx.clone();

                    tokio::spawn(async move {
                        if let Ok(connection) = incoming.await {
                            let remote = connection.remote_address();
                            let node_id = connection
                                .peer_identity()
                                .and_then(|id| {
                                    id.downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>()
                                        .ok()
                                })
                                .and_then(|certs| {
                                    certs.first().map(crate::config::node_id_from_cert_der)
                                })
                                .unwrap_or_else(NodeId::new);
                            Self::publish_datapath_insert(
                                &datapath,
                                node_id,
                                connection.clone(),
                                remote,
                            );
                            let state = ConnectionState {
                                connection,
                                node_id,
                                remote_endpoint: remote,
                                last_activity: Instant::now(),
                                stats: ConnectionStats::default(),
                            };
                            connections.write().await.insert(node_id, state);
                            endpoint_by_addr.write().await.insert(remote, node_id);
                            event_tx
                                .send(TransportEvent::Connected {
                                    node_id,
                                    endpoint: remote,
                                })
                                .ok();

                            let c1 = connections.clone();
                            let s1 = stats.clone();
                            let e1 = event_tx.clone();
                            tokio::spawn(async move {
                                Self::datagram_receiver(c1, s1, e1, node_id).await;
                            });

                            let c2 = connections.clone();
                            let s2 = stats.clone();
                            let e2 = event_tx.clone();
                            let b2 = bi_stream_tx.clone();
                            tokio::spawn(async move {
                                Self::stream_receiver(c2, s2, e2, b2, node_id).await;
                            });
                        }
                    });
                }
            });
            self._worker_handles.push(accept_worker);
        }

        info!("Transport engine started");
        Ok(())
    }

    /// Subscribe to transport events
    pub fn subscribe(&self) -> broadcast::Receiver<TransportEvent> {
        self.event_tx.subscribe()
    }

    /// Command processor loop
    #[allow(clippy::too_many_arguments)]
    async fn command_processor(
        connections: Arc<RwLock<HashMap<NodeId, ConnectionState>>>,
        endpoint_by_addr: Arc<RwLock<HashMap<SocketAddr, NodeId>>>,
        datapath: Arc<ArcSwap<HashMap<NodeId, Arc<PeerDatapath>>>>,
        stats: Arc<RwLock<TransportStats>>,
        event_tx: broadcast::Sender<TransportEvent>,
        endpoint: Endpoint,
        _config: TransportConfig,
        mut command_rx: mpsc::UnboundedReceiver<TransportCommand>,
    ) {
        while let Some(cmd) = command_rx.recv().await {
            match cmd {
                TransportCommand::Connect {
                    node_id,
                    endpoint: addr,
                    response,
                } => {
                    let result = Self::connect_inner(
                        &connections,
                        &endpoint_by_addr,
                        &datapath,
                        &stats,
                        &event_tx,
                        &endpoint,
                        node_id,
                        addr,
                    )
                    .await;
                    let _ = response.send(result);
                }
                TransportCommand::Disconnect { node_id, response } => {
                    Self::disconnect_inner(&connections, &endpoint_by_addr, &datapath, node_id)
                        .await;
                    let _ = response.send(());
                }
                TransportCommand::OpenStream { node_id, response } => {
                    let result = Self::open_stream_inner(&connections, node_id).await;
                    let _ = response.send(result);
                }
                TransportCommand::GetStats { response } => {
                    let s = stats.read().await.clone();
                    let _ = response.send(s);
                }
                TransportCommand::Shutdown => {
                    info!("Transport engine shutting down");
                    break;
                }
            }
        }
    }

    /// Connect to a peer
    #[allow(clippy::too_many_arguments)]
    async fn connect_inner(
        connections: &Arc<RwLock<HashMap<NodeId, ConnectionState>>>,
        endpoint_by_addr: &Arc<RwLock<HashMap<SocketAddr, NodeId>>>,
        datapath: &ArcSwap<HashMap<NodeId, Arc<PeerDatapath>>>,
        stats: &Arc<RwLock<TransportStats>>,
        event_tx: &broadcast::Sender<TransportEvent>,
        endpoint: &Endpoint,
        node_id: NodeId,
        addr: SocketAddr,
    ) -> Result<()> {
        // Check if already connected
        {
            let conns = connections.read().await;
            if conns.contains_key(&node_id) {
                return Ok(());
            }
        }

        debug!("Connecting to {} at {}", node_id, addr);

        let connect_fut = endpoint.connect(addr, "oxide-mesh")?;
        let connection = connect_fut
            .await
            .map_err(|e| TransportError::ConnectionFailed(e.to_string()))?;

        Self::publish_datapath_insert(datapath, node_id, connection.clone(), addr);
        let state = ConnectionState {
            connection,
            node_id,
            remote_endpoint: addr,
            last_activity: Instant::now(),
            stats: ConnectionStats::default(),
        };

        {
            let mut conns = connections.write().await;
            conns.insert(node_id, state);
        }

        {
            let mut addrs = endpoint_by_addr.write().await;
            addrs.insert(addr, node_id);
        }

        {
            let mut s = stats.write().await;
            s.active_connections += 1;
            s.total_connections += 1;
        }

        event_tx
            .send(TransportEvent::Connected {
                node_id,
                endpoint: addr,
            })
            .ok();

        // Spawn datagram receiver
        let c1 = connections.clone();
        let s1 = stats.clone();
        let e1 = event_tx.clone();

        tokio::spawn(async move {
            Self::datagram_receiver(c1, s1, e1, node_id).await;
        });

        // Spawn stream receiver
        let c2 = connections.clone();
        let s2 = stats.clone();
        let e2 = event_tx.clone();

        let b2 = Arc::new(ArcSwap::from_pointee(None));
        tokio::spawn(async move {
            Self::stream_receiver(c2, s2, e2, b2, node_id).await;
        });

        Ok(())
    }

    /// Disconnect from a peer
    async fn disconnect_inner(
        connections: &Arc<RwLock<HashMap<NodeId, ConnectionState>>>,
        endpoint_by_addr: &Arc<RwLock<HashMap<SocketAddr, NodeId>>>,
        datapath: &ArcSwap<HashMap<NodeId, Arc<PeerDatapath>>>,
        node_id: NodeId,
    ) {
        Self::publish_datapath_remove(datapath, &node_id);
        let mut conns = connections.write().await;
        if let Some(state) = conns.remove(&node_id) {
            state.connection.close(0u32.into(), b"disconnect");
            let mut addrs = endpoint_by_addr.write().await;
            addrs.remove(&state.remote_endpoint);
        }
    }

    /// Open a bidirectional stream
    async fn open_stream_inner(
        connections: &Arc<RwLock<HashMap<NodeId, ConnectionState>>>,
        node_id: NodeId,
    ) -> Result<SendStream> {
        let conns = connections.read().await;
        let state = conns.get(&node_id).ok_or(TransportError::NotConnected)?;

        let (send, _recv) = state
            .connection
            .open_bi()
            .await
            .map_err(|e| TransportError::StreamError(e.to_string()))?;

        Ok(send)
    }

    /// Datagram receiver loop
    async fn datagram_receiver(
        connections: Arc<RwLock<HashMap<NodeId, ConnectionState>>>,
        stats: Arc<RwLock<TransportStats>>,
        event_tx: broadcast::Sender<TransportEvent>,
        node_id: NodeId,
    ) {
        let mut fec_decoder = crate::fec::XorFecDecoder::new();
        loop {
            let conn = {
                let conns = connections.read().await;
                conns.get(&node_id).map(|s| s.connection.clone())
            };

            let Some(connection) = conn else {
                break;
            };

            match connection.read_datagram().await {
                Ok(bytes) => {
                    let mut decoded_any = false;
                    if bytes.starts_with(&crate::fec::FEC_MAGIC) {
                        fec_decoder.insert_bytes(&bytes, |payload| {
                            if let Ok(packet) = WirePacket::from_bytes(payload) {
                                decoded_any = true;
                                event_tx
                                    .send(TransportEvent::DatagramReceived {
                                        from: node_id,
                                        packet,
                                    })
                                    .ok();
                            }
                        });
                    } else if let Ok(packet) = WirePacket::from_bytes(&bytes) {
                        decoded_any = true;
                        event_tx
                            .send(TransportEvent::DatagramReceived {
                                from: node_id,
                                packet,
                            })
                            .ok();
                    }

                    if decoded_any {
                        {
                            let mut s = stats.write().await;
                            s.datagrams_received += 1;
                            s.bytes_received += bytes.len() as u64;
                        }

                        let mut conns = connections.write().await;
                        if let Some(state) = conns.get_mut(&node_id) {
                            state.stats.datagrams_received += 1;
                            state.stats.bytes_received += bytes.len() as u64;
                            state.last_activity = Instant::now();
                        }
                    }
                }
                Err(quinn::ConnectionError::ApplicationClosed { .. }) => {
                    break;
                }
                Err(e) => {
                    warn!("Datagram read error for {}: {}", node_id, e);
                    break;
                }
            }
        }

        // Clean up
        let mut conns = connections.write().await;
        conns.remove(&node_id);
    }

    /// Stream receiver loop
    async fn stream_receiver(
        connections: Arc<RwLock<HashMap<NodeId, ConnectionState>>>,
        stats: Arc<RwLock<TransportStats>>,
        event_tx: broadcast::Sender<TransportEvent>,
        bi_stream_tx: Arc<ArcSwap<Option<BiStreamSender>>>,
        node_id: NodeId,
    ) {
        let conn = {
            let conns = connections.read().await;
            conns.get(&node_id).map(|s| s.connection.clone())
        };

        let Some(connection) = conn else {
            return;
        };

        loop {
            match connection.accept_bi().await {
                Ok((send, recv)) => {
                    let stream_id = send.id().index();
                    event_tx
                        .send(TransportEvent::StreamOpened { node_id, stream_id })
                        .ok();

                    let (send, recv) = if let Some(tx) = bi_stream_tx.load().as_ref() {
                        match tx.send((node_id, send, recv)) {
                            Ok(()) => continue,
                            Err(err) => (err.0.1, err.0.2),
                        }
                    } else {
                        (send, recv)
                    };

                    let stats = stats.clone();
                    let event_tx = event_tx.clone();

                    tokio::spawn(async move {
                        Self::handle_stream(send, recv, stats, event_tx, node_id, stream_id).await;
                    });
                }
                Err(quinn::ConnectionError::ApplicationClosed { .. }) => {
                    break;
                }
                Err(e) => {
                    warn!("Stream accept error for {}: {}", node_id, e);
                    break;
                }
            }
        }
    }

    /// Handle a single stream
    async fn handle_stream(
        _send: SendStream,
        mut recv: RecvStream,
        stats: Arc<RwLock<TransportStats>>,
        event_tx: broadcast::Sender<TransportEvent>,
        node_id: NodeId,
        stream_id: u64,
    ) {
        let mut buffer = vec![0u8; 65536];

        loop {
            match recv.read(&mut buffer).await {
                Ok(Some(n)) => {
                    let data = Bytes::copy_from_slice(&buffer[..n]);

                    {
                        let mut s = stats.write().await;
                        s.bytes_received += n as u64;
                    }

                    event_tx
                        .send(TransportEvent::StreamData {
                            node_id,
                            stream_id,
                            data,
                            fin: false,
                        })
                        .ok();
                }
                Ok(None) => {
                    event_tx
                        .send(TransportEvent::StreamData {
                            node_id,
                            stream_id,
                            data: Bytes::new(),
                            fin: true,
                        })
                        .ok();
                    event_tx
                        .send(TransportEvent::StreamClosed { node_id, stream_id })
                        .ok();
                    break;
                }
                Err(e) => {
                    warn!("Stream read error: {}", e);
                    break;
                }
            }
        }
    }

    /// Monitor connection health and idle timeouts
    async fn connection_monitor(
        connections: Arc<RwLock<HashMap<NodeId, ConnectionState>>>,
        endpoint_by_addr: Arc<RwLock<HashMap<SocketAddr, NodeId>>>,
        event_tx: broadcast::Sender<TransportEvent>,
        idle_timeout: Duration,
    ) {
        let mut interval = tokio::time::interval(Duration::from_secs(5));

        loop {
            interval.tick().await;

            let now = Instant::now();
            let mut timed_out = Vec::new();

            {
                let conns = connections.read().await;
                for (node_id, state) in conns.iter() {
                    if now.duration_since(state.last_activity) > idle_timeout {
                        timed_out.push(*node_id);
                    }
                }
            }

            for node_id in timed_out {
                warn!("Connection timed out for {}", node_id);
                event_tx
                    .send(TransportEvent::Disconnected {
                        node_id,
                        reason: "Idle timeout".into(),
                    })
                    .ok();

                let mut conns = connections.write().await;
                if let Some(state) = conns.remove(&node_id) {
                    state.connection.close(0u32.into(), b"idle timeout");
                    let mut addrs = endpoint_by_addr.write().await;
                    addrs.remove(&state.remote_endpoint);
                }
            }
        }
    }
}

impl TransportHandle {
    /// Subscribe to transport events
    pub fn subscribe(&self) -> broadcast::Receiver<TransportEvent> {
        self.event_tx.subscribe()
    }

    /// Connect to a peer
    pub async fn connect(&self, node_id: NodeId, endpoint: SocketAddr) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.command_tx.send(TransportCommand::Connect {
            node_id,
            endpoint,
            response: tx,
        })?;
        rx.await
            .map_err(|_| TransportError::Internal("Command channel closed".into()))?
    }

    /// Disconnect from a peer
    pub async fn disconnect(&self, node_id: NodeId) {
        let (tx, rx) = oneshot::channel();
        let _ = self.command_tx.send(TransportCommand::Disconnect {
            node_id,
            response: tx,
        });
        let _ = rx.await;
    }

    /// Lock-free, zero-oneshot datagram send directly on the calling worker thread.
    #[inline]
    pub fn send_datagram_fast(&self, node_id: NodeId, raw_frame: Bytes) -> Result<()> {
        let table = self.datapath.load();
        let peer = table.get(&node_id).ok_or(TransportError::NotConnected)?;
        let len = raw_frame.len() as u64;
        peer.connection.send_datagram(raw_frame)?;
        peer.counters.record_tx(len);
        Ok(())
    }

    /// Zero-alloc XOR FEC (`OFEC`, `K=4`) datagram send for lossy paths.
    pub fn send_datagram_fec(&self, node_id: NodeId, raw_frame: &[u8]) -> Result<()> {
        use crate::fec::{FEC_HEADER_LEN, MAX_FEC_PAYLOAD};
        if raw_frame.len() > MAX_FEC_PAYLOAD {
            return self.send_datagram_fast(node_id, Bytes::copy_from_slice(raw_frame));
        }
        let table = self.datapath.load();
        let peer = table.get(&node_id).ok_or(TransportError::NotConnected)?;
        let mut d_buf = [0u8; FEC_HEADER_LEN + MAX_FEC_PAYLOAD];
        let mut p_buf = [0u8; FEC_HEADER_LEN + MAX_FEC_PAYLOAD];
        let encoded = {
            let mut enc = peer
                .fec_encoder
                .lock()
                .map_err(|_| TransportError::Config("FEC encoder mutex poisoned".into()))?;
            enc.encode_into(raw_frame, &mut d_buf, &mut p_buf)
        };
        if let Some((d_len, p_len_opt)) = encoded {
            peer.connection
                .send_datagram(Bytes::copy_from_slice(&d_buf[..d_len]))?;
            peer.counters.record_tx(d_len as u64);
            if let Some(p_len) = p_len_opt {
                peer.connection
                    .send_datagram(Bytes::copy_from_slice(&p_buf[..p_len]))?;
                peer.counters.record_tx(p_len as u64);
            }
            Ok(())
        } else {
            self.send_datagram_fast(node_id, Bytes::copy_from_slice(raw_frame))
        }
    }

    /// Adaptive datagram send: automatically enables XOR FEC when QUIC observes path packet loss.
    #[inline]
    pub fn send_datagram_adaptive(&self, node_id: NodeId, raw_frame: Bytes) -> Result<()> {
        let has_loss = {
            let table = self.datapath.load();
            table
                .get(&node_id)
                .map(|p| p.connection.stats().path.lost_packets > 0)
                .unwrap_or(false)
        };
        if has_loss {
            self.send_datagram_fec(node_id, &raw_frame)
        } else {
            self.send_datagram_fast(node_id, raw_frame)
        }
    }

    /// Snapshot total QUIC path `(sent_packets, lost_packets)` across all active peers.
    pub fn path_packet_counters(&self) -> (u64, u64) {
        let table = self.datapath.load();
        table.values().fold((0u64, 0u64), |(sent, lost), p| {
            let st = p.connection.stats().path;
            (
                sent.saturating_add(st.sent_packets),
                lost.saturating_add(st.lost_packets),
            )
        })
    }

    /// Snapshot active peer datapath telemetry without blocking the hot path.
    pub fn active_peers_snapshot(&self) -> Vec<(NodeId, SocketAddr, u16, u64, u64)> {
        use std::sync::atomic::Ordering;
        let table = self.datapath.load();
        table
            .values()
            .map(|p| {
                (
                    p.node_id,
                    p.remote_endpoint,
                    p.counters.confirmed_pmtu.load(Ordering::Relaxed),
                    p.counters.bytes_received.load(Ordering::Relaxed),
                    p.counters.bytes_sent.load(Ordering::Relaxed),
                )
            })
            .collect()
    }

    /// Send a datagram (lock-free fast path)
    pub async fn send_datagram(&self, node_id: NodeId, packet: WirePacket) -> Result<()> {
        let bytes = Bytes::from(packet.to_bytes());
        self.send_datagram_fast(node_id, bytes)
    }

    /// Open a bidirectional stream
    pub async fn open_stream(&self, node_id: NodeId) -> Result<SendStream> {
        let (tx, rx) = oneshot::channel();
        self.command_tx.send(TransportCommand::OpenStream {
            node_id,
            response: tx,
        })?;
        rx.await
            .map_err(|_| TransportError::Internal("Command channel closed".into()))?
    }

    /// Open a full bidirectional QUIC stream (`SendStream`, `RecvStream`) lock-free.
    pub async fn open_bi_stream(&self, node_id: NodeId) -> Result<(SendStream, RecvStream)> {
        let dp = self
            .datapath
            .load()
            .get(&node_id)
            .cloned()
            .ok_or(TransportError::NotConnected)?;
        dp.connection.open_bi().await.map_err(TransportError::Quinn)
    }

    /// Subscribe to incoming bidirectional QUIC streams for service multiplexing.
    pub fn subscribe_bi_streams(&self) -> BiStreamReceiver {
        let (tx, rx) = mpsc::unbounded_channel();
        self.bi_stream_tx.store(Arc::new(Some(tx)));
        rx
    }

    /// Get transport statistics
    pub async fn stats(&self) -> TransportStats {
        let (tx, rx) = oneshot::channel();
        let _ = self
            .command_tx
            .send(TransportCommand::GetStats { response: tx });
        rx.await.unwrap_or_default()
    }

    /// Shutdown the transport
    pub fn shutdown(&self) {
        let _ = self.command_tx.send(TransportCommand::Shutdown);
    }
}
