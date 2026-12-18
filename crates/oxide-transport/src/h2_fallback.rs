//! HTTP/2 (`h2` over TLS 1.3 + ClientHello Fragmentation + Browser Mimicry) Fallback Tunnel
//!
//! When ISPs filter or rate-limit QUIC/UDP, this transport disguises `WirePacket`s as
//! realistic Chromium HTTPS/2 (`h2`, `http/1.1` ALPN, `X25519MLKEM768` PQC, browser `SETTINGS`,
//! `sec-fetch-*` headers, `application/x-ndjson` streaming MIME, and length-padded frames).

use crate::cdn_bridge::FragmentedTcpStream;
use crate::config::pqc_crypto_provider;
use bytes::{BufMut, Bytes, BytesMut};
use oxide_protocol::WirePacket;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;

const CHROME_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

/// Configuration for browser-mimicking HTTP/2 fallback tunnel
#[derive(Debug, Clone)]
pub struct H2FallbackConfig {
    pub edge_domain: String,
    pub edge_addr: SocketAddr,
    pub path: String,
    pub user_agent: String,
    pub use_tls: bool,
    pub sni_split_offset: Option<usize>,
    pub split_delay_ms: u64,
    pub max_padding_bytes: u16,
}

impl Default for H2FallbackConfig {
    fn default() -> Self {
        Self {
            edge_domain: "relay.oxide.mesh.ir".to_string(),
            edge_addr: "127.0.0.1:443".parse().unwrap(),
            path: "/api/v2/telemetry/stream".to_string(),
            user_agent: CHROME_USER_AGENT.to_string(),
            use_tls: true,
            sni_split_offset: Some(3),
            split_delay_ms: 4,
            max_padding_bytes: 48,
        }
    }
}

/// Build a PQC-enabled `rustls` `TlsConnector` advertising browser-like ALPN `["h2", "http/1.1"]`.
pub fn build_h2_tls_connector() -> Result<TlsConnector, io::Error> {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = pqc_crypto_provider(true);
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| io::Error::other(e.to_string()))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    // Real browsers always advertise both h2 and http/1.1 in ALPN
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsConnector::from(Arc::new(cfg)))
}

/// Encode a `WirePacket` with random-length padding (`[u32 payload_len][u16 pad_len][payload][pad]`)
/// to obscure packet-length side channels from DPI.
#[inline]
pub fn encode_h2_packet_padded(pkt: &WirePacket, max_padding: u16) -> Bytes {
    let raw = pkt.to_bytes();
    let pad_len = if max_padding > 0 {
        (pkt.header.packet_id as usize * 17 + raw.len()) % (max_padding as usize + 1)
    } else {
        0
    };
    let mut out = BytesMut::with_capacity(8 + raw.len() + pad_len);
    out.put_u32(raw.len() as u32);
    out.put_u16(pad_len as u16);
    out.put_u16(0); // keeps 8-byte alignment for zero-copy PacketHeader::ref_from_bytes
    out.extend_from_slice(&raw);
    if pad_len > 0 {
        out.put_bytes(0x20, pad_len); // ASCII space padding mimics JSON/NDJSON whitespace
    }
    out.freeze()
}

#[inline]
pub fn encode_h2_packet(pkt: &WirePacket) -> Bytes {
    encode_h2_packet_padded(pkt, 0)
}

pub fn drain_h2_packets(buf: &mut BytesMut) -> Vec<WirePacket> {
    let mut out = Vec::new();
    while buf.len() >= 8 {
        let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        let pad_len = u16::from_be_bytes([buf[4], buf[5]]) as usize;
        if len > 65536 || pad_len > 2048 {
            buf.clear();
            break;
        }
        if buf.len() < 8 + len + pad_len {
            break;
        }
        let _ = buf.split_to(8);
        let frame = buf.split_to(len);
        if pad_len > 0 {
            let _ = buf.split_to(pad_len);
        }
        if let Ok(pkt) = WirePacket::from_bytes(&frame) {
            out.push(pkt);
        }
    }
    out
}

/// Full-duplex browser-mimicking HTTP/2 fallback bridge for `WirePacket`s.
pub struct H2TunnelBridge {
    tx_outbound: mpsc::Sender<WirePacket>,
    rx_inbound: mpsc::Receiver<WirePacket>,
    connected: Arc<AtomicBool>,
    pub frames_tx: Arc<AtomicU64>,
    pub frames_rx: Arc<AtomicU64>,
}

impl H2TunnelBridge {
    /// Connect over TCP (+ optional ClientHello fragmentation + TLS 1.3 ALPN `h2/http1.1`) and open a browser-like HTTP/2 stream.
    pub async fn connect(cfg: H2FallbackConfig) -> Result<Self, io::Error> {
        let tcp = TcpStream::connect(cfg.edge_addr).await?;
        let _ = tcp.set_nodelay(true);
        let frag = FragmentedTcpStream::new(
            tcp,
            cfg.sni_split_offset,
            Duration::from_millis(cfg.split_delay_ms),
        );

        if cfg.use_tls {
            let connector = build_h2_tls_connector()?;
            let server_name = rustls::pki_types::ServerName::try_from(cfg.edge_domain.clone())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
            let tls_stream = connector.connect(server_name, frag).await?;
            Self::handshake_h2_stream(tls_stream, &cfg).await
        } else {
            Self::handshake_h2_stream(frag, &cfg).await
        }
    }

    /// Perform HTTP/2 client handshake using Chromium-like `SETTINGS` and request headers.
    pub async fn handshake_h2_stream<S>(io: S, cfg: &H2FallbackConfig) -> Result<Self, io::Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut h2_builder = h2::client::Builder::new();
        h2_builder
            .initial_window_size(6_291_456)
            .initial_connection_window_size(15_728_640)
            .max_concurrent_streams(1000)
            .max_header_list_size(262_144);

        let (client, h2_conn) = h2_builder
            .handshake(io)
            .await
            .map_err(|e| io::Error::other(format!("h2 handshake failed: {e}")))?;

        let connected = Arc::new(AtomicBool::new(true));
        let conn_flag = connected.clone();
        tokio::spawn(async move {
            let _ = h2_conn.await;
            conn_flag.store(false, Ordering::SeqCst);
        });

        let origin = format!("https://{}", cfg.edge_domain);
        let req = http::Request::builder()
            .method(http::Method::POST)
            .uri(format!("{origin}{}", cfg.path))
            .header("user-agent", cfg.user_agent.as_str())
            .header("accept", "application/json, text/plain, */*")
            .header("accept-language", "en-US,en;q=0.9")
            .header("cache-control", "no-cache")
            .header("content-type", "application/x-ndjson")
            .header("origin", origin.as_str())
            .header("referer", format!("{origin}/"))
            .header(
                "sec-ch-ua",
                "\"Chromium\";v=\"134\", \"Not:A-Brand\";v=\"24\"",
            )
            .header("sec-ch-ua-mobile", "?0")
            .header("sec-ch-ua-platform", "\"Linux\"")
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .body(())
            .map_err(|e| io::Error::other(e.to_string()))?;

        let mut client = client
            .ready()
            .await
            .map_err(|e| io::Error::other(format!("h2 client ready failed: {e}")))?;

        let (resp_fut, mut send_stream) = client
            .send_request(req, false)
            .map_err(|e| io::Error::other(format!("h2 send_request failed: {e}")))?;

        let (tx_outbound, mut rx_outbound) = mpsc::channel::<WirePacket>(256);
        let (tx_inbound, rx_inbound) = mpsc::channel::<WirePacket>(256);
        let frames_tx = Arc::new(AtomicU64::new(0));
        let frames_rx = Arc::new(AtomicU64::new(0));

        let max_pad = cfg.max_padding_bytes;
        let ftx = frames_tx.clone();
        let tx_flag = connected.clone();
        tokio::spawn(async move {
            let _keep_client = client;
            while let Some(pkt) = rx_outbound.recv().await {
                let frame = encode_h2_packet_padded(&pkt, max_pad);
                send_stream.reserve_capacity(frame.len());
                if send_stream.send_data(frame, false).is_err() {
                    break;
                }
                ftx.fetch_add(1, Ordering::Relaxed);
            }
            tx_flag.store(false, Ordering::SeqCst);
        });

        let frx = frames_rx.clone();
        let rx_flag = connected.clone();
        tokio::spawn(async move {
            let Ok(resp) = resp_fut.await else {
                rx_flag.store(false, Ordering::SeqCst);
                return;
            };
            let mut body = resp.into_body();
            let mut acc = BytesMut::with_capacity(8192);
            while let Some(chunk_res) = body.data().await {
                let Ok(chunk) = chunk_res else {
                    break;
                };
                let _ = body.flow_control().release_capacity(chunk.len());
                acc.extend_from_slice(&chunk);
                for pkt in drain_h2_packets(&mut acc) {
                    frx.fetch_add(1, Ordering::Relaxed);
                    if tx_inbound.send(pkt).await.is_err() {
                        return;
                    }
                }
            }
            rx_flag.store(false, Ordering::SeqCst);
        });

        Ok(Self {
            tx_outbound,
            rx_inbound,
            connected,
            frames_tx,
            frames_rx,
        })
    }

    pub async fn send_packet(&self, pkt: WirePacket) -> Result<(), io::Error> {
        if !self.is_connected() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "H2 fallback tunnel closed",
            ));
        }
        self.tx_outbound
            .send(pkt)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "H2 outbound channel closed"))
    }

    pub async fn recv_packet(&mut self) -> Option<WirePacket> {
        self.rx_inbound.recv().await
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }
}
