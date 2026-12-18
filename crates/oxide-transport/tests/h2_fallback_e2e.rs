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
