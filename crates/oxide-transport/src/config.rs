//! QUIC transport configuration

use crate::error::TransportError;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{ClientConfig, ServerConfig, TransportConfig as QuinnTransportConfig, VarInt};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::sync::Arc;
use std::time::Duration;

/// Transport configuration
#[derive(Debug)]
pub struct TransportConfig {
    /// Local bind addresses for UDP sockets
    pub bind_addrs: Vec<std::net::SocketAddr>,
    /// Maximum concurrent connections
    pub max_connections: usize,
    /// Idle timeout
    pub idle_timeout: Duration,
    /// Keepalive interval
    pub keepalive_interval: Duration,
    /// Maximum datagram frame size
    pub max_datagram_size: usize,
    /// Enable 0-RTT
    pub enable_0rtt: bool,
    /// Congestion control algorithm
    pub congestion_control: CongestionControl,
    /// Server TLS certificate (for listeners)
    pub server_cert: Option<CertificateDer<'static>>,
    /// Server TLS private key (for listeners)
    pub server_key: Option<PrivateKeyDer<'static>>,
    /// Client root CA certificates
    pub root_certs: Vec<CertificateDer<'static>>,
    /// Client TLS certificate for mTLS
    pub client_cert: Option<CertificateDer<'static>>,
    /// Client TLS private key for mTLS
    pub client_key: Option<PrivateKeyDer<'static>>,
    /// Require mTLS client authentication on server
    pub require_client_auth: bool,
    /// Enable Post-Quantum hybrid key exchange (`X25519MLKEM768`) by default
    pub post_quantum: bool,
    /// ALPN protocols
    pub alpn: Vec<Vec<u8>>,
}

impl Clone for TransportConfig {
    fn clone(&self) -> Self {
        Self {
            bind_addrs: self.bind_addrs.clone(),
            max_connections: self.max_connections,
            idle_timeout: self.idle_timeout,
            keepalive_interval: self.keepalive_interval,
            max_datagram_size: self.max_datagram_size,
            enable_0rtt: self.enable_0rtt,
            congestion_control: self.congestion_control,
            server_cert: self.server_cert.clone(),
            server_key: self.server_key.as_ref().map(|k| k.clone_key()),
            root_certs: self.root_certs.clone(),
            client_cert: self.client_cert.clone(),
            client_key: self.client_key.as_ref().map(|k| k.clone_key()),
            require_client_auth: self.require_client_auth,
            post_quantum: self.post_quantum,
            alpn: self.alpn.clone(),
        }
    }
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            bind_addrs: vec!["0.0.0.0:0".parse().unwrap(), "[::]:0".parse().unwrap()],
            max_connections: 10000,
            idle_timeout: Duration::from_secs(30),
            keepalive_interval: Duration::from_secs(10),
            max_datagram_size: 65536,
            enable_0rtt: true,
            congestion_control: CongestionControl::Bbr,
            server_cert: None,
            server_key: None,
            root_certs: Vec::new(),
            client_cert: None,
            client_key: None,
            require_client_auth: true,
            post_quantum: true,
            alpn: vec![b"oxide-mesh/1".to_vec()],
        }
    }
}

impl TransportConfig {
    /// Populate default mesh TLS certificate/key (`CN=oxide-mesh`) when no custom PKI is provided
    /// so `DaemonEngine` can both accept inbound QUIC connections and verify peers.
    pub fn with_default_mesh_tls(mut self) -> Self {
        const DEFAULT_MESH_CERT: &[u8] = &[
            48, 130, 1, 207, 48, 130, 1, 117, 160, 3, 2, 1, 2, 2, 20, 72, 151, 216, 122, 226, 201,
            116, 193, 85, 91, 84, 99, 14, 4, 95, 255, 87, 65, 4, 51, 48, 10, 6, 8, 42, 134, 72,
            206, 61, 4, 3, 2, 48, 21, 49, 19, 48, 17, 6, 3, 85, 4, 3, 12, 10, 111, 120, 105, 100,
            101, 45, 109, 101, 115, 104, 48, 30, 23, 13, 50, 54, 49, 50, 49, 56, 48, 57, 53, 52,
            49, 49, 90, 23, 13, 51, 54, 49, 50, 49, 53, 48, 57, 53, 52, 49, 49, 90, 48, 21, 49, 19,
            48, 17, 6, 3, 85, 4, 3, 12, 10, 111, 120, 105, 100, 101, 45, 109, 101, 115, 104, 48,
            89, 48, 19, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 8, 42, 134, 72, 206, 61, 3, 1, 7, 3,
            66, 0, 4, 247, 24, 151, 67, 188, 89, 75, 77, 247, 81, 133, 35, 143, 189, 216, 238, 159,
            252, 34, 145, 129, 45, 13, 232, 10, 230, 196, 31, 143, 133, 237, 93, 246, 122, 194,
            179, 128, 95, 93, 47, 100, 144, 25, 109, 29, 42, 151, 99, 45, 78, 230, 217, 157, 252,
            202, 36, 76, 246, 58, 36, 149, 181, 178, 235, 163, 129, 162, 48, 129, 159, 48, 29, 6,
            3, 85, 29, 14, 4, 22, 4, 20, 237, 65, 74, 77, 30, 9, 103, 113, 82, 96, 224, 95, 82,
            241, 21, 69, 108, 185, 37, 39, 48, 31, 6, 3, 85, 29, 35, 4, 24, 48, 22, 128, 20, 237,
            65, 74, 77, 30, 9, 103, 113, 82, 96, 224, 95, 82, 241, 21, 69, 108, 185, 37, 39, 48, 9,
            6, 3, 85, 29, 19, 4, 2, 48, 0, 48, 11, 6, 3, 85, 29, 15, 4, 4, 3, 2, 5, 160, 48, 29, 6,
            3, 85, 29, 37, 4, 22, 48, 20, 6, 8, 43, 6, 1, 5, 5, 7, 3, 1, 6, 8, 43, 6, 1, 5, 5, 7,
            3, 2, 48, 38, 6, 3, 85, 29, 17, 4, 31, 48, 29, 130, 10, 111, 120, 105, 100, 101, 45,
            109, 101, 115, 104, 130, 9, 108, 111, 99, 97, 108, 104, 111, 115, 116, 135, 4, 127, 0,
            0, 1, 48, 10, 6, 8, 42, 134, 72, 206, 61, 4, 3, 2, 3, 72, 0, 48, 69, 2, 32, 19, 70,
            106, 18, 133, 85, 111, 221, 242, 193, 24, 104, 204, 223, 243, 81, 179, 141, 162, 173,
            24, 195, 227, 51, 178, 49, 37, 181, 234, 153, 27, 12, 2, 33, 0, 221, 50, 41, 201, 13,
            15, 172, 235, 162, 228, 235, 237, 95, 206, 9, 90, 66, 63, 142, 99, 245, 4, 75, 29, 39,
            240, 33, 145, 69, 42, 190, 67,
        ];
        const DEFAULT_MESH_KEY: &[u8] = &[
            48, 129, 135, 2, 1, 0, 48, 19, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 8, 42, 134, 72,
            206, 61, 3, 1, 7, 4, 109, 48, 107, 2, 1, 1, 4, 32, 242, 220, 18, 189, 219, 254, 221,
            33, 48, 145, 57, 223, 20, 204, 37, 104, 98, 251, 194, 78, 95, 230, 247, 183, 222, 194,
            37, 165, 219, 22, 202, 107, 161, 68, 3, 66, 0, 4, 247, 24, 151, 67, 188, 89, 75, 77,
            247, 81, 133, 35, 143, 189, 216, 238, 159, 252, 34, 145, 129, 45, 13, 232, 10, 230,
            196, 31, 143, 133, 237, 93, 246, 122, 194, 179, 128, 95, 93, 47, 100, 144, 25, 109, 29,
            42, 151, 99, 45, 78, 230, 217, 157, 252, 202, 36, 76, 246, 58, 36, 149, 181, 178, 235,
        ];
        if self.server_cert.is_none() && self.server_key.is_none() {
            let cert = CertificateDer::from(DEFAULT_MESH_CERT.to_vec());
            let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(DEFAULT_MESH_KEY.to_vec()));
            self.server_cert = Some(cert.clone());
            self.server_key = Some(key);
            if self.root_certs.is_empty() {
                self.root_certs.push(cert);
            }
            self.require_client_auth = false;
        }
        self
    }
}

/// Congestion control algorithms
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CongestionControl {
    Cubic,
    Bbr,
    NewReno,
}

impl CongestionControl {
    /// Apply the selected congestion control algorithm to a Quinn `TransportConfig`.
    pub fn configure(&self, transport: &mut QuinnTransportConfig) {
        match self {
            CongestionControl::Cubic => {
                transport.congestion_controller_factory(Arc::new(
                    quinn::congestion::CubicConfig::default(),
                ));
            }
            CongestionControl::Bbr => {
                transport.congestion_controller_factory(Arc::new(
                    quinn::congestion::BbrConfig::default(),
                ));
            }
            CongestionControl::NewReno => {
                transport.congestion_controller_factory(Arc::new(
                    quinn::congestion::NewRenoConfig::default(),
                ));
            }
        }
    }
}

/// Derive a deterministic `NodeId` from a peer's TLS certificate DER.
pub fn node_id_from_cert_der(cert: &CertificateDer<'_>) -> oxide_core::NodeId {
    let hash = blake3::hash(cert.as_ref());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash.as_bytes()[..16]);
    oxide_core::NodeId::from_bytes(bytes)
}

/// Build client configuration with `aws-lc-rs` provider and optional mTLS identity
/// Build an `aws-lc-rs` `CryptoProvider` with `X25519MLKEM768` post-quantum hybrid KEX prioritized when `post_quantum` is `true`.
pub fn pqc_crypto_provider(post_quantum: bool) -> Arc<rustls::crypto::CryptoProvider> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    if post_quantum {
        provider.kx_groups = vec![
            rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
            rustls::crypto::aws_lc_rs::kx_group::X25519,
            rustls::crypto::aws_lc_rs::kx_group::SECP256R1,
            rustls::crypto::aws_lc_rs::kx_group::SECP384R1,
        ];
    } else {
        provider
            .kx_groups
            .retain(|g| g.name() != rustls::NamedGroup::X25519MLKEM768);
    }
    Arc::new(provider)
}

/// Build client configuration with PQC-prioritized `aws-lc-rs` provider and optional mTLS identity
pub fn make_client_config(config: &TransportConfig) -> Result<ClientConfig, TransportError> {
    let mut root_store = rustls::RootCertStore::empty();
    for cert in &config.root_certs {
        root_store
            .add(cert.clone())
            .map_err(|e| TransportError::Config(e.to_string()))?;
    }

    let provider = pqc_crypto_provider(config.post_quantum);
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| TransportError::Config(e.to_string()))?
        .with_root_certificates(root_store);

    let mut client_crypto = match (&config.client_cert, &config.client_key) {
        (Some(cert), Some(key)) => builder
            .with_client_auth_cert(vec![cert.clone()], key.clone_key())
            .map_err(|e| TransportError::Config(e.to_string()))?,
        _ => builder.with_no_client_auth(),
    };

    client_crypto.alpn_protocols = config.alpn.clone();

    let mut transport = QuinnTransportConfig::default();
    if let Ok(idle) = config.idle_timeout.try_into() {
        transport.max_idle_timeout(Some(idle));
    }
    transport.keep_alive_interval(Some(config.keepalive_interval));
    transport.datagram_receive_buffer_size(Some(config.max_datagram_size));
    transport.datagram_send_buffer_size(config.max_datagram_size);
    config.congestion_control.configure(&mut transport);

    let quic_crypto = QuicClientConfig::try_from(client_crypto)
        .map_err(|e| TransportError::Config(e.to_string()))?;
    let mut client_config = ClientConfig::new(Arc::new(quic_crypto));
    client_config.transport_config(Arc::new(transport));

    Ok(client_config)
}

/// Build server configuration with `aws-lc-rs` provider and mTLS when `root_certs` are provided
pub fn make_server_config(config: &TransportConfig) -> Result<ServerConfig, TransportError> {
    let cert = config
        .server_cert
        .as_ref()
        .ok_or_else(|| TransportError::Config("Missing server certificate".into()))?;
    let key = config
        .server_key
        .as_ref()
        .ok_or_else(|| TransportError::Config("Missing server key".into()))?;

    let provider = pqc_crypto_provider(config.post_quantum);
    let base_builder = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| TransportError::Config(e.to_string()))?;

    let mut server_crypto = if config.require_client_auth && !config.root_certs.is_empty() {
        let mut root_store = rustls::RootCertStore::empty();
        for rc in &config.root_certs {
            root_store
                .add(rc.clone())
                .map_err(|e| TransportError::Config(e.to_string()))?;
        }
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(root_store),
            provider.clone(),
        )
        .build()
        .map_err(|e| TransportError::Config(e.to_string()))?;
        base_builder
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![cert.clone()], key.clone_key())
            .map_err(|e| TransportError::Config(e.to_string()))?
    } else {
        base_builder
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key.clone_key())
            .map_err(|e| TransportError::Config(e.to_string()))?
    };

    server_crypto.alpn_protocols = config.alpn.clone();

    let mut transport = QuinnTransportConfig::default();
    if let Ok(idle) = config.idle_timeout.try_into() {
        transport.max_idle_timeout(Some(idle));
    }
    transport.keep_alive_interval(Some(config.keepalive_interval));
    transport.datagram_receive_buffer_size(Some(config.max_datagram_size));
    transport.datagram_send_buffer_size(config.max_datagram_size);
    config.congestion_control.configure(&mut transport);
    transport.max_concurrent_bidi_streams(VarInt::from_u32(100));
    transport.max_concurrent_uni_streams(VarInt::from_u32(1000));

    let quic_crypto = QuicServerConfig::try_from(server_crypto)
        .map_err(|e| TransportError::Config(e.to_string()))?;
    let mut server_config = ServerConfig::with_crypto(Arc::new(quic_crypto));
    server_config.transport_config(Arc::new(transport));

    Ok(server_config)
}
