//! End-to-end verification of HTTP/2 (`h2`) fallback tunnel over fragmented TCP when QUIC/UDP is blocked.

use bytes::{Bytes, BytesMut};
use oxide_core::PacketType;
use oxide_protocol::WirePacket;
use oxide_transport::circuit_breaker::{
    CircuitBreakerConfig, CircuitStatus, FallbackMode, TransportCircuitBreaker,
};
use oxide_transport::h2_fallback::{
    H2FallbackConfig, H2TunnelBridge, drain_h2_packets, encode_h2_packet,
};
use std::time::Duration;
use tokio::net::TcpListener;

#[tokio::test]
async fn h2_fallback_tunnels_wire_packets_bidirectionally_over_fragmented_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    // Minimal HTTP/2 server verifying browser-like headers and echoing padded WirePackets back
    let srv_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut h2_srv = h2::server::handshake(tcp).await.unwrap();
        while let Some(Ok((req, mut respond))) = h2_srv.accept().await {
            tokio::spawn(async move {
                assert_eq!(req.uri().path(), "/api/v2/telemetry/stream");
                assert!(
                    req.headers()
                        .get("user-agent")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .contains("Chrome/")
                );
                assert_eq!(
                    req.headers()
                        .get("sec-fetch-mode")
                        .and_then(|v| v.to_str().ok()),
                    Some("cors")
                );
                let mut req_body = req.into_body();
                let resp = http::Response::builder()
                    .status(200)
                    .header("content-type", "application/x-ndjson")
                    .body(())
                    .unwrap();
                let mut send_stream = respond.send_response(resp, false).unwrap();

                let mut acc = BytesMut::new();
                while let Some(Ok(chunk)) = req_body.data().await {
                    let _ = req_body.flow_control().release_capacity(chunk.len());
                    acc.extend_from_slice(&chunk);
                    for pkt in drain_h2_packets(&mut acc) {
                        let frame = encode_h2_packet(&pkt);
                        send_stream.reserve_capacity(frame.len());
                        send_stream.send_data(frame, false).unwrap();
                    }
                }
            });
        }
    });

    let mut bridge = H2TunnelBridge::connect(H2FallbackConfig {
        edge_domain: "localhost".into(),
        edge_addr: addr,
        use_tls: false,
        sni_split_offset: Some(3),
        split_delay_ms: 1,
        ..Default::default()
    })
    .await
    .expect("H2TunnelBridge connect");

    let pkt = WirePacket::new(
        PacketType::Ipv4,
        77,
        Bytes::from_static(b"iran-h2-quic-fallback"),
    )
    .unwrap();
    bridge.send_packet(pkt.clone()).await.unwrap();

    let echoed = tokio::time::timeout(Duration::from_secs(3), bridge.recv_packet())
        .await
        .expect("H2 echo timeout")
        .expect("H2 echoed packet");

    assert_eq!(echoed.header.packet_id, 77);
    assert_eq!(echoed.payload, Bytes::from_static(b"iran-h2-quic-fallback"));
    drop(bridge);
    let _ = tokio::time::timeout(Duration::from_secs(2), srv_task).await;
}

#[test]
fn circuit_breaker_trips_to_fallback_h2_by_default() {
    let mut cb = TransportCircuitBreaker::new(CircuitBreakerConfig {
        loss_threshold_percent: 85.0,
        trigger_duration: Duration::from_millis(0),
        recovery_success_threshold: 2,
        probe_interval: Duration::from_secs(1),
        fallback_mode: FallbackMode::H2First,
    });
    let mut now = std::time::Instant::now();
    for i in 0..50 {
        cb.record_sample(i >= 45, now);
    }
    now += Duration::from_millis(10);
    for i in 0..50 {
        cb.record_sample(i >= 45, now);
    }
    assert_eq!(cb.status(), CircuitStatus::FallbackH2);
    cb.record_recovery_ping(true);
    assert_eq!(cb.status(), CircuitStatus::FallbackH2);
    cb.record_recovery_ping(true);
    assert_eq!(cb.status(), CircuitStatus::PrimaryUdp);
}

#[tokio::test]
async fn h2_fallback_tls13_pqc_over_fragmented_tcp_roundtrips_wire_packet() {
    use oxide_transport::cdn_bridge::FragmentedTcpStream;
    use oxide_transport::config::pqc_crypto_provider;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
    use std::sync::Arc;
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    const CERT: &[u8] = &[
        48, 130, 1, 193, 48, 130, 1, 103, 160, 3, 2, 1, 2, 2, 20, 68, 235, 53, 25, 61, 102, 10,
        153, 70, 7, 28, 68, 105, 79, 38, 229, 186, 162, 116, 254, 48, 10, 6, 8, 42, 134, 72, 206,
        61, 4, 3, 2, 48, 20, 49, 18, 48, 16, 6, 3, 85, 4, 3, 12, 9, 108, 111, 99, 97, 108, 104,
        111, 115, 116, 48, 30, 23, 13, 50, 54, 49, 50, 49, 56, 48, 55, 53, 54, 48, 53, 90, 23, 13,
        51, 54, 49, 50, 49, 53, 48, 55, 53, 54, 48, 53, 90, 48, 20, 49, 18, 48, 16, 6, 3, 85, 4, 3,
        12, 9, 108, 111, 99, 97, 108, 104, 111, 115, 116, 48, 89, 48, 19, 6, 7, 42, 134, 72, 206,
        61, 2, 1, 6, 8, 42, 134, 72, 206, 61, 3, 1, 7, 3, 66, 0, 4, 225, 221, 165, 236, 14, 139,
        141, 91, 208, 66, 255, 108, 137, 214, 187, 255, 135, 127, 17, 148, 173, 57, 5, 189, 140,
        187, 225, 238, 5, 87, 252, 209, 203, 60, 27, 169, 86, 20, 168, 19, 4, 111, 207, 146, 40,
        48, 150, 132, 16, 194, 42, 221, 19, 248, 85, 114, 90, 145, 249, 231, 237, 148, 31, 106,
        163, 129, 150, 48, 129, 147, 48, 29, 6, 3, 85, 29, 14, 4, 22, 4, 20, 94, 24, 114, 254, 9,
        11, 148, 10, 0, 250, 206, 145, 0, 178, 222, 43, 124, 90, 192, 246, 48, 31, 6, 3, 85, 29,
        35, 4, 24, 48, 22, 128, 20, 94, 24, 114, 254, 9, 11, 148, 10, 0, 250, 206, 145, 0, 178,
        222, 43, 124, 90, 192, 246, 48, 9, 6, 3, 85, 29, 19, 4, 2, 48, 0, 48, 11, 6, 3, 85, 29, 15,
        4, 4, 3, 2, 5, 160, 48, 29, 6, 3, 85, 29, 37, 4, 22, 48, 20, 6, 8, 43, 6, 1, 5, 5, 7, 3, 1,
        6, 8, 43, 6, 1, 5, 5, 7, 3, 2, 48, 26, 6, 3, 85, 29, 17, 4, 19, 48, 17, 130, 9, 108, 111,
        99, 97, 108, 104, 111, 115, 116, 135, 4, 127, 0, 0, 1, 48, 10, 6, 8, 42, 134, 72, 206, 61,
        4, 3, 2, 3, 72, 0, 48, 69, 2, 32, 6, 181, 141, 242, 226, 142, 84, 46, 247, 5, 233, 194,
        203, 40, 37, 232, 135, 234, 237, 50, 4, 223, 175, 177, 155, 168, 249, 191, 109, 188, 25,
        14, 2, 33, 0, 238, 172, 178, 191, 83, 67, 60, 230, 96, 56, 98, 179, 197, 75, 64, 168, 241,
        218, 47, 151, 24, 134, 45, 242, 6, 106, 190, 56, 16, 245, 46, 199,
    ];
    const KEY: &[u8] = &[
        48, 129, 135, 2, 1, 0, 48, 19, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 8, 42, 134, 72, 206,
        61, 3, 1, 7, 4, 109, 48, 107, 2, 1, 1, 4, 32, 230, 194, 182, 67, 133, 68, 161, 195, 221,
        177, 206, 175, 9, 214, 234, 125, 73, 0, 113, 99, 194, 57, 188, 45, 70, 119, 149, 159, 167,
        86, 158, 126, 161, 68, 3, 66, 0, 4, 225, 221, 165, 236, 14, 139, 141, 91, 208, 66, 255,
        108, 137, 214, 187, 255, 135, 127, 17, 148, 173, 57, 5, 189, 140, 187, 225, 238, 5, 87,
        252, 209, 203, 60, 27, 169, 86, 20, 168, 19, 4, 111, 207, 146, 40, 48, 150, 132, 16, 194,
        42, 221, 19, 248, 85, 114, 90, 145, 249, 231, 237, 148, 31, 106,
    ];

    let cert = CertificateDer::from(CERT.to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec()));
    let provider = pqc_crypto_provider(true);

    let mut srv_tls_cfg = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], key)
        .unwrap();
    srv_tls_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(srv_tls_cfg));

    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    let mut cli_tls_cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    cli_tls_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let connector = TlsConnector::from(Arc::new(cli_tls_cfg));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let srv_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let tls = acceptor.accept(tcp).await.unwrap();
        let mut h2_srv = h2::server::handshake(tls).await.unwrap();
        while let Some(Ok((req, mut respond))) = h2_srv.accept().await {
            tokio::spawn(async move {
                let mut req_body = req.into_body();
                let resp = http::Response::builder().status(200).body(()).unwrap();
                let mut send_stream = respond.send_response(resp, false).unwrap();
                let mut acc = BytesMut::new();
                while let Some(Ok(chunk)) = req_body.data().await {
                    let _ = req_body.flow_control().release_capacity(chunk.len());
                    acc.extend_from_slice(&chunk);
                    for pkt in drain_h2_packets(&mut acc) {
                        let frame = encode_h2_packet(&pkt);
                        send_stream.reserve_capacity(frame.len());
                        send_stream.send_data(frame, false).unwrap();
                    }
                }
            });
        }
    });

    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let frag = FragmentedTcpStream::new(tcp, Some(3), Duration::from_millis(1));
    let tls_stream = connector
        .connect(ServerName::try_from("localhost").unwrap(), frag)
        .await
        .unwrap();
    assert_eq!(
        tls_stream.get_ref().1.alpn_protocol(),
        Some(b"h2".as_slice())
    );
    assert_eq!(
        tls_stream
            .get_ref()
            .1
            .negotiated_key_exchange_group()
            .unwrap()
            .name(),
        rustls::NamedGroup::X25519MLKEM768
    );

    let cfg = H2FallbackConfig {
        edge_domain: "localhost".into(),
        edge_addr: addr,
        ..Default::default()
    };
    let mut bridge = H2TunnelBridge::handshake_h2_stream(tls_stream, &cfg)
        .await
        .unwrap();
    let pkt = WirePacket::new(
        PacketType::Ipv4,
        101,
        Bytes::from_static(b"tls13-pqc-h2-verified"),
    )
    .unwrap();
    bridge.send_packet(pkt).await.unwrap();
    let echoed = tokio::time::timeout(Duration::from_secs(3), bridge.recv_packet())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(echoed.header.packet_id, 101);
    assert_eq!(echoed.payload, Bytes::from_static(b"tls13-pqc-h2-verified"));
    drop(bridge);
    let _ = tokio::time::timeout(Duration::from_secs(1), srv_task).await;
}
