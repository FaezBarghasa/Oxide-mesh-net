//! Real TLS + FragmentedTcpStream + Signed WS Auth E2E tests for Cloudflare Free & Iranian CDNs

use bytes::Bytes;
use ed25519_dalek::SigningKey;
use oxide_core::{NodeId, PacketType};
use oxide_protocol::WirePacket;
use oxide_transport::cdn_bridge::{CdnEdgeConfig, CdnEdgeTunnelClient, FragmentedTcpStream};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn test_cdn_tls_connector_loads_webpki_roots() {
    let _connector = CdnEdgeTunnelClient::build_tls_connector();
}

#[test]
fn test_ws_auth_header_sign_and_verify() {
    let mut rng = rand::rng();
    let sk = SigningKey::generate(&mut rng);
    let node_id = NodeId::new();
    let header = CdnEdgeTunnelClient::sign_ws_auth(node_id, &sk);
    assert_eq!(
        CdnEdgeTunnelClient::verify_ws_auth(&header, 60),
        Some(node_id)
    );

    let tampered = format!("{header}ff");
    assert_eq!(CdnEdgeTunnelClient::verify_ws_auth(&tampered, 60), None);
}

#[tokio::test]
async fn test_fragmented_tcp_stream_non_blocking_split() {
    let (a, mut b) = tokio::io::duplex(256);
    let mut frag = FragmentedTcpStream::new(a, Some(5), Duration::from_millis(2));

    let n = frag.write(b"CLIENT_HELLO_CLOUDFLARE").await.unwrap();
    assert_eq!(n, 5);
    let mut head = [0u8; 5];
    b.read_exact(&mut head).await.unwrap();
    assert_eq!(&head, b"CLIEN");

    frag.write_all(b"T_HELLO_CLOUDFLARE").await.unwrap();
    let mut tail = [0u8; 18];
    b.read_exact(&mut tail).await.unwrap();
    assert_eq!(&tail, b"T_HELLO_CLOUDFLARE");

    let node = NodeId::new();
    let pkt = WirePacket::new(PacketType::Ipv4, 1, Bytes::from_static(b"cf-free")).unwrap();
    let frame = CdnEdgeTunnelClient::encode_frame(node, &pkt);
    let (dec_node, dec_pkt, _) = CdnEdgeTunnelClient::decode_frame(&frame).unwrap();
    assert_eq!(dec_node, node);
    assert_eq!(dec_pkt.payload.as_ref(), b"cf-free");
    assert_eq!(CdnEdgeConfig::default().ws_path, "/ws/v1/telemetry");
}
