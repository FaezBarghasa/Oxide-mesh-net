//! Real TLS 1.3 + ClientHello-Fragmented + RFC 6455 WebSocket CDN Edge Bridge
//!
//! Encapsulates `WirePacket`s in genuine RFC 6455 binary WebSocket frames over `rustls` TLS 1.3,
//! with optional TCP ClientHello SNI fragmentation (`sni_split_offset` + `split_delay_ms`).

use bytes::{BufMut, BytesMut};
use futures_util::{SinkExt, StreamExt};
use oxide_core::NodeId;
use oxide_protocol::WirePacket;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tracing::{info, warn};

/// Framing magic for framed WebSocket/TCP stream packets
pub const WS_RELAY_FRAME_MAGIC: u32 = 0x5753_4F58; // "WSOX"

/// CDN Edge Relay Profile configuration
#[derive(Debug, Clone)]
pub struct CdnEdgeConfig {
    pub edge_domain: String,
    pub edge_addr: SocketAddr,
    pub port: u16,
    pub ws_path: String,
    pub custom_host_header: Option<String>,
    pub use_tls: bool,
    pub sni_split_offset: Option<usize>,
    pub split_delay_ms: u64,
    pub keepalive_interval: Duration,
}

impl Default for CdnEdgeConfig {
    fn default() -> Self {
        Self {
            edge_domain: "relay.oxide.mesh.ir".to_string(),
            edge_addr: "127.0.0.1:443".parse().unwrap(),
            port: 443,
            ws_path: "/ws/v1/telemetry".to_string(),
            custom_host_header: None,
            use_tls: true,
            sni_split_offset: Some(3),
            split_delay_ms: 4,
            keepalive_interval: Duration::from_secs(15),
        }
    }
}

/// TCP stream wrapper that fragments the first outbound write (TLS ClientHello) at `split_offset`.
pub struct FragmentedTcpStream<S> {
    inner: S,
    split_offset: Option<usize>,
    split_delay: Duration,
    first_write_done: bool,
    pending_sleep: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl<S> FragmentedTcpStream<S> {
    pub fn new(inner: S, split_offset: Option<usize>, split_delay: Duration) -> Self {
        Self {
            inner,
            split_offset,
            split_delay,
            first_write_done: false,
            pending_sleep: None,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for FragmentedTcpStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for FragmentedTcpStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if let Some(sleep) = self.pending_sleep.as_mut() {
            match sleep.as_mut().poll(cx) {
                Poll::Ready(()) => self.pending_sleep = None,
                Poll::Pending => return Poll::Pending,
            }
        }
        if !self.first_write_done
            && let Some(offset) = self.split_offset
            && offset > 0
            && buf.len() > offset
        {
            match Pin::new(&mut self.inner).poll_write(cx, &buf[..offset]) {
                Poll::Ready(Ok(n)) => {
                    self.first_write_done = true;
                    if !self.split_delay.is_zero() {
                        let delay = self.split_delay.min(Duration::from_millis(50));
                        let mut sleep = Box::pin(tokio::time::sleep(delay));
                        let _ = sleep.as_mut().poll(cx);
                        self.pending_sleep = Some(sleep);
                    }
                    return Poll::Ready(Ok(n));
                }
                other => return other,
            }
        }
        self.first_write_done = true;
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Statistics for CDN Edge tunnel
#[derive(Debug, Default)]
pub struct CdnTunnelStats {
    pub packets_sent: AtomicU64,
    pub packets_received: AtomicU64,
    pub bytes_sent: AtomicU64,
    pub bytes_received: AtomicU64,
    pub reconnects: AtomicU64,
}

/// Client tunnel streaming packets through an Edge CDN via real TLS 1.3 + RFC 6455 WebSocket
pub struct CdnEdgeTunnelClient {
    config: CdnEdgeConfig,
    local_node_id: NodeId,
    stats: Arc<CdnTunnelStats>,
    is_connected: Arc<AtomicBool>,
}

impl CdnEdgeTunnelClient {
    pub fn new(config: CdnEdgeConfig, local_node_id: NodeId) -> Self {
        Self {
            config,
            local_node_id,
            stats: Arc::new(CdnTunnelStats::default()),
            is_connected: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn build_ws_uri(&self) -> String {
        let scheme = if self.config.use_tls { "wss" } else { "ws" };
        let host = self
            .config
            .custom_host_header
            .as_deref()
            .unwrap_or(&self.config.edge_domain);
        format!(
            "{}://{}:{}{}",
            scheme, host, self.config.port, self.config.ws_path
        )
    }

    /// Encode a WirePacket into length-prefixed CDN relay framing:
    /// `[Magic (4B) | Target NodeId (16B) | Payload Len (4B) | Payload]`
    pub fn encode_frame(target_node: NodeId, packet: &WirePacket) -> Vec<u8> {
        let raw_pkt = packet.to_bytes();
        let mut buf = BytesMut::with_capacity(24 + raw_pkt.len());
        buf.put_u32_le(WS_RELAY_FRAME_MAGIC);
        buf.put_slice(target_node.as_bytes());
        buf.put_u32_le(raw_pkt.len() as u32);
        buf.put_slice(&raw_pkt);
        buf.freeze().to_vec()
    }

    /// Decode a length-prefixed CDN relay frame
    pub fn decode_frame(buf: &[u8]) -> Option<(NodeId, WirePacket, usize)> {
        if buf.len() < 24 {
            return None;
        }
        let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if magic != WS_RELAY_FRAME_MAGIC {
            return None;
        }
        let target_node = NodeId::from_bytes(buf[4..20].try_into().ok()?);
        let payload_len = u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]) as usize;
        if buf.len() < 24 + payload_len {
            return None;
        }
        let packet = WirePacket::from_bytes(&buf[24..24 + payload_len]).ok()?;
        Some((target_node, packet, 24 + payload_len))
    }

    /// Build a TLS 1.3 connector loaded with Mozilla/WebPKI root CAs (Cloudflare & Iranian CDNs).
    pub fn build_tls_connector() -> TlsConnector {
        let root_store =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("valid TLS versions")
            .with_root_certificates(root_store)
            .with_no_client_auth();
        TlsConnector::from(Arc::new(cfg))
    }

    /// Create a signed `X-Oxide-Auth` header value: `<node_id>.<unix_ts>.<ed25519_pub_hex>.<sig_hex>`.
    pub fn sign_ws_auth(node_id: NodeId, signing_key: &ed25519_dalek::SigningKey) -> String {
        use ed25519_dalek::Signer;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let msg = format!("{node_id}.{ts}");
        let sig = signing_key.sign(msg.as_bytes());
        let pub_hex = hex::encode(signing_key.verifying_key().to_bytes());
        let sig_hex = hex::encode(sig.to_bytes());
        format!("{node_id}.{ts}.{pub_hex}.{sig_hex}")
    }

    /// Verify `X-Oxide-Auth` header within a `max_skew_secs` window.
    pub fn verify_ws_auth(header: &str, max_skew_secs: u64) -> Option<NodeId> {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let parts: Vec<&str> = header.split('.').collect();
        if parts.len() != 4 {
            return None;
        }
        let node_id: NodeId = parts[0].parse().ok()?;
        let ts: u64 = parts[1].parse().ok()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if now.abs_diff(ts) > max_skew_secs {
            return None;
        }
        let pub_bytes: [u8; 32] = hex::decode(parts[2]).ok()?.try_into().ok()?;
        let sig_bytes: [u8; 64] = hex::decode(parts[3]).ok()?.try_into().ok()?;
        let vk = VerifyingKey::from_bytes(&pub_bytes).ok()?;
        let sig = Signature::from_bytes(&sig_bytes);
        let msg = format!("{node_id}.{ts}");
        vk.verify(msg.as_bytes(), &sig).ok()?;
        Some(node_id)
    }

    /// Connect and initiate bidirectional RFC 6455 WebSocket streaming over TLS/TCP
    pub async fn start_streaming(
        self: Arc<Self>,
        outbound_rx: mpsc::Receiver<(NodeId, WirePacket)>,
        inbound_tx: mpsc::Sender<(NodeId, WirePacket)>,
    ) {
        let config = self.config.clone();
        let stats = self.stats.clone();
        let connected = self.is_connected.clone();
        let this = self.clone();
        let outbound_rx = Arc::new(tokio::sync::Mutex::new(outbound_rx));

        tokio::spawn(async move {
            loop {
                info!(
                    "Connecting to CDN edge '{}:{}' (TLS={})...",
                    config.edge_domain, config.port, config.use_tls
                );

                let Ok(tcp) = TcpStream::connect(config.edge_addr).await else {
                    warn!("Failed TCP connect to CDN edge {}", config.edge_addr);
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    continue;
                };

                let frag = FragmentedTcpStream::new(
                    tcp,
                    config.sni_split_offset,
                    Duration::from_millis(config.split_delay_ms),
                );

                let ws_uri = this.build_ws_uri();
                let Ok(mut req) = ws_uri.into_client_request() else {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    continue;
                };
                if let Ok(val) = this.local_node_id.to_string().parse() {
                    req.headers_mut().insert("X-Oxide-Node-Id", val);
                }

                if config.use_tls {
                    let connector = Self::build_tls_connector();
                    let sni = config
                        .custom_host_header
                        .as_deref()
                        .unwrap_or(&config.edge_domain)
                        .to_string();
                    let Ok(server_name) = rustls::pki_types::ServerName::try_from(sni) else {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        continue;
                    };
                    match connector.connect(server_name, frag).await {
                        Ok(tls_stream) => {
                            if let Ok((ws_stream, _)) =
                                tokio_tungstenite::client_async(req, tls_stream).await
                            {
                                Self::pump_ws(
                                    ws_stream,
                                    &stats,
                                    &connected,
                                    &outbound_rx,
                                    &inbound_tx,
                                )
                                .await;
                            }
                        }
                        Err(e) => warn!("CDN TLS handshake failed: {}", e),
                    }
                } else if let Ok((ws_stream, _)) = tokio_tungstenite::client_async(req, frag).await
                {
                    Self::pump_ws(ws_stream, &stats, &connected, &outbound_rx, &inbound_tx).await;
                }

                connected.store(false, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }

    async fn pump_ws<S>(
        ws_stream: tokio_tungstenite::WebSocketStream<S>,
        stats: &Arc<CdnTunnelStats>,
        connected: &Arc<AtomicBool>,
        outbound_rx: &Arc<tokio::sync::Mutex<mpsc::Receiver<(NodeId, WirePacket)>>>,
        inbound_tx: &mpsc::Sender<(NodeId, WirePacket)>,
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        connected.store(true, Ordering::Relaxed);
        stats.reconnects.fetch_add(1, Ordering::Relaxed);
        let (mut ws_sink, mut ws_recv) = ws_stream.split();

        let stats_tx = stats.clone();
        let rx_clone = outbound_rx.clone();
        let send_task = tokio::spawn(async move {
            loop {
                let next_item = {
                    let mut lock = rx_clone.lock().await;
                    lock.recv().await
                };
                match next_item {
                    Some((target, packet)) => {
                        let frame = Self::encode_frame(target, &packet);
                        let len = frame.len() as u64;
                        if ws_sink.send(Message::Binary(frame.into())).await.is_err() {
                            break;
                        }
                        stats_tx.packets_sent.fetch_add(1, Ordering::Relaxed);
                        stats_tx.bytes_sent.fetch_add(len, Ordering::Relaxed);
                    }
                    None => break,
                }
            }
        });

        while let Some(Ok(msg)) = ws_recv.next().await {
            if let Message::Binary(bin) = msg
                && let Some((from_node, packet, consumed)) = Self::decode_frame(&bin)
            {
                stats.packets_received.fetch_add(1, Ordering::Relaxed);
                stats
                    .bytes_received
                    .fetch_add(consumed as u64, Ordering::Relaxed);
                let _ = inbound_tx.send((from_node, packet)).await;
            }
        }

        send_task.abort();
    }

    pub fn is_connected(&self) -> bool {
        self.is_connected.load(Ordering::Relaxed)
    }

    pub fn stats(&self) -> &Arc<CdnTunnelStats> {
        &self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use oxide_core::PacketType;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn test_cdn_edge_frame_roundtrip() {
        let node = NodeId::new();
        let payload = Bytes::from_static(b"HELLO_IRAN_CDN");
        let packet = WirePacket::new(PacketType::Ipv4, 100, payload.clone()).unwrap();

        let encoded = CdnEdgeTunnelClient::encode_frame(node, &packet);
        assert!(encoded.len() > 24);

        let (target, decoded_packet, consumed) =
            CdnEdgeTunnelClient::decode_frame(&encoded).unwrap();
        assert_eq!(target, node);
        assert_eq!(decoded_packet.payload, payload);
        assert_eq!(consumed, encoded.len());
    }

    #[test]
    fn test_ws_uri_formatting() {
        let client = CdnEdgeTunnelClient::new(
            CdnEdgeConfig {
                edge_domain: "arvan.oxide.ir".to_string(),
                custom_host_header: Some("edge.parspack.com".to_string()),
                ..Default::default()
            },
            NodeId::new(),
        );
        assert_eq!(
            client.build_ws_uri(),
            "wss://edge.parspack.com:443/ws/v1/telemetry"
        );
    }

    #[tokio::test]
    async fn test_client_hello_fragmentation_splits_initial_write() {
        let (a, mut b) = tokio::io::duplex(256);
        let mut frag = FragmentedTcpStream::new(a, Some(3), Duration::ZERO);

        let n1 = frag.write(b"CLIENT_HELLO_SNI").await.unwrap();
        assert_eq!(n1, 3);

        let mut first = [0u8; 32];
        let r1 = b.read(&mut first).await.unwrap();
        assert_eq!(&first[..r1], b"CLI");

        frag.write_all(b"ENT_HELLO_SNI").await.unwrap();
        let mut rest = [0u8; 32];
        let r2 = b.read(&mut rest).await.unwrap();
        assert_eq!(&rest[..r2], b"ENT_HELLO_SNI");
    }
}
