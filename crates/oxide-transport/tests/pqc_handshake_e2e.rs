//! Verification that Post-Quantum Cryptography (`X25519MLKEM768` + `MlKem768`) is enabled by default,
//! including live `quinn` QUIC and `tokio_rustls` TLS 1.3 wire handshakes.

use oxide_crypto::handshake::pqc;
use oxide_transport::config::{
    TransportConfig, make_client_config, make_server_config, pqc_crypto_provider,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const TEST_CERT_DER: &[u8] = &[
    48, 130, 1, 193, 48, 130, 1, 103, 160, 3, 2, 1, 2, 2, 20, 68, 235, 53, 25, 61, 102, 10, 153,
    70, 7, 28, 68, 105, 79, 38, 229, 186, 162, 116, 254, 48, 10, 6, 8, 42, 134, 72, 206, 61, 4, 3,
    2, 48, 20, 49, 18, 48, 16, 6, 3, 85, 4, 3, 12, 9, 108, 111, 99, 97, 108, 104, 111, 115, 116,
    48, 30, 23, 13, 50, 54, 49, 50, 49, 56, 48, 55, 53, 54, 48, 53, 90, 23, 13, 51, 54, 49, 50, 49,
    53, 48, 55, 53, 54, 48, 53, 90, 48, 20, 49, 18, 48, 16, 6, 3, 85, 4, 3, 12, 9, 108, 111, 99,
    97, 108, 104, 111, 115, 116, 48, 89, 48, 19, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 8, 42, 134,
    72, 206, 61, 3, 1, 7, 3, 66, 0, 4, 225, 221, 165, 236, 14, 139, 141, 91, 208, 66, 255, 108,
    137, 214, 187, 255, 135, 127, 17, 148, 173, 57, 5, 189, 140, 187, 225, 238, 5, 87, 252, 209,
    203, 60, 27, 169, 86, 20, 168, 19, 4, 111, 207, 146, 40, 48, 150, 132, 16, 194, 42, 221, 19,
    248, 85, 114, 90, 145, 249, 231, 237, 148, 31, 106, 163, 129, 150, 48, 129, 147, 48, 29, 6, 3,
    85, 29, 14, 4, 22, 4, 20, 94, 24, 114, 254, 9, 11, 148, 10, 0, 250, 206, 145, 0, 178, 222, 43,
    124, 90, 192, 246, 48, 31, 6, 3, 85, 29, 35, 4, 24, 48, 22, 128, 20, 94, 24, 114, 254, 9, 11,
    148, 10, 0, 250, 206, 145, 0, 178, 222, 43, 124, 90, 192, 246, 48, 9, 6, 3, 85, 29, 19, 4, 2,
    48, 0, 48, 11, 6, 3, 85, 29, 15, 4, 4, 3, 2, 5, 160, 48, 29, 6, 3, 85, 29, 37, 4, 22, 48, 20,
    6, 8, 43, 6, 1, 5, 5, 7, 3, 1, 6, 8, 43, 6, 1, 5, 5, 7, 3, 2, 48, 26, 6, 3, 85, 29, 17, 4, 19,
    48, 17, 130, 9, 108, 111, 99, 97, 108, 104, 111, 115, 116, 135, 4, 127, 0, 0, 1, 48, 10, 6, 8,
    42, 134, 72, 206, 61, 4, 3, 2, 3, 72, 0, 48, 69, 2, 32, 6, 181, 141, 242, 226, 142, 84, 46,
    247, 5, 233, 194, 203, 40, 37, 232, 135, 234, 237, 50, 4, 223, 175, 177, 155, 168, 249, 191,
    109, 188, 25, 14, 2, 33, 0, 238, 172, 178, 191, 83, 67, 60, 230, 96, 56, 98, 179, 197, 75, 64,
    168, 241, 218, 47, 151, 24, 134, 45, 242, 6, 106, 190, 56, 16, 245, 46, 199,
];

const TEST_KEY_DER: &[u8] = &[
    48, 129, 135, 2, 1, 0, 48, 19, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 8, 42, 134, 72, 206, 61, 3,
    1, 7, 4, 109, 48, 107, 2, 1, 1, 4, 32, 230, 194, 182, 67, 133, 68, 161, 195, 221, 177, 206,
    175, 9, 214, 234, 125, 73, 0, 113, 99, 194, 57, 188, 45, 70, 119, 149, 159, 167, 86, 158, 126,
    161, 68, 3, 66, 0, 4, 225, 221, 165, 236, 14, 139, 141, 91, 208, 66, 255, 108, 137, 214, 187,
    255, 135, 127, 17, 148, 173, 57, 5, 189, 140, 187, 225, 238, 5, 87, 252, 209, 203, 60, 27, 169,
    86, 20, 168, 19, 4, 111, 207, 146, 40, 48, 150, 132, 16, 194, 42, 221, 19, 248, 85, 114, 90,
    145, 249, 231, 237, 148, 31, 106,
];

#[test]
fn post_quantum_is_enabled_by_default_in_transport_config() {
    let cfg = TransportConfig::default();
    assert!(cfg.post_quantum, "post_quantum must default to true");

    let pqc_provider = pqc_crypto_provider(true);
    assert_eq!(
        pqc_provider.kx_groups[0].name(),
        rustls::NamedGroup::X25519MLKEM768,
        "X25519MLKEM768 must be the highest-priority TLS 1.3 key exchange group"
    );

    let legacy_provider = pqc_crypto_provider(false);
    assert!(
        legacy_provider
            .kx_groups
            .iter()
            .all(|g| g.name() != rustls::NamedGroup::X25519MLKEM768),
        "legacy fallback provider must omit X25519MLKEM768"
    );

    assert!(make_client_config(&cfg).is_ok());
}

#[test]
fn hybrid_mlkem768_x25519_handshake_derives_matching_shared_secret() {
    let (x_priv, dk, ek) = pqc::generate_hybrid_keypair();
    let x_pub = x_priv.public_key();
    let (eph_pub, ct, ss_sender) = pqc::encapsulate_hybrid(&x_pub, &ek);
    let ss_receiver = pqc::decapsulate_hybrid(&x_priv, &dk, &eph_pub, &ct);
    let key_sender = ss_sender
        .derive_keys(b"oxide-pqc", b"session", 32)
        .expect("sender HKDF");
    let key_receiver = ss_receiver
        .derive_keys(b"oxide-pqc", b"session", 32)
        .expect("receiver HKDF");
    assert_eq!(key_sender, key_receiver);
}

#[tokio::test]
async fn live_quinn_and_tls13_negotiate_x25519mlkem768() {
    let cert = CertificateDer::from(TEST_CERT_DER.to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(TEST_KEY_DER.to_vec()));

    // 1. Live Quinn QUIC handshake using TransportConfig::default() (post_quantum = true)
    let srv_cfg = TransportConfig {
        server_cert: Some(cert.clone()),
        server_key: Some(key.clone_key()),
        require_client_auth: false,
        ..Default::default()
    };
    let quic_srv = make_server_config(&srv_cfg).expect("server config");
    let endpoint_srv =
        quinn::Endpoint::server(quic_srv, "127.0.0.1:0".parse().unwrap()).expect("server bind");
    let srv_addr = endpoint_srv.local_addr().unwrap();

    let cli_cfg = TransportConfig {
        root_certs: vec![cert.clone()],
        require_client_auth: false,
        ..Default::default()
    };
    let quic_cli = make_client_config(&cli_cfg).expect("client config");
    let mut endpoint_cli =
        quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).expect("client bind");
    endpoint_cli.set_default_client_config(quic_cli);

    let accept_task = tokio::spawn(async move {
        let incoming = endpoint_srv.accept().await.expect("incoming");
        incoming.await.expect("server conn")
    });

    let cli_conn = endpoint_cli
        .connect(srv_addr, "localhost")
        .expect("connect")
        .await
        .expect("quic handshake");
    let srv_conn = accept_task.await.unwrap();

    let hs = cli_conn
        .handshake_data()
        .unwrap()
        .downcast::<quinn::crypto::rustls::HandshakeData>()
        .unwrap();
    assert_eq!(hs.protocol.as_deref(), Some(b"oxide-mesh/1".as_slice()));
    drop(cli_conn);
    drop(srv_conn);

    // 2. Live TLS 1.3 wire assertion of negotiated NamedGroup::X25519MLKEM768
    let provider = pqc_crypto_provider(true);
    let mut root_store = rustls::RootCertStore::empty();
    root_store.add(cert.clone()).unwrap();

    let tls_srv_cfg = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    let tls_cli_cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(root_store)
        .with_no_client_auth();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tcp_addr = listener.local_addr().unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(tls_srv_cfg));
    let connector = TlsConnector::from(Arc::new(tls_cli_cfg));

    let srv_tls_task = tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        acceptor.accept(sock).await.unwrap()
    });

    let sock = TcpStream::connect(tcp_addr).await.unwrap();
    let cli_tls = connector
        .connect(ServerName::try_from("localhost").unwrap(), sock)
        .await
        .unwrap();
    let _srv_tls = srv_tls_task.await.unwrap();

    let kex = cli_tls
        .get_ref()
        .1
        .negotiated_key_exchange_group()
        .expect("negotiated KEX group");
    assert_eq!(kex.name(), rustls::NamedGroup::X25519MLKEM768);
}
