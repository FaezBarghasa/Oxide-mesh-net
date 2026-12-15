//! Live end-to-end WebSocket control plane test (Bearer auth + postcard Delta/Command/Ack)

use futures_util::{SinkExt, StreamExt};
use oxide_daemon::config::DaemonConfig;
use oxide_daemon::engine::DaemonEngine;
use oxide_daemon::ipc::ws_server::{ControlCommand, NodeState, WsServerFrame};
use std::net::Ipv4Addr;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

#[tokio::test]
async fn test_ws_control_server_auth_and_postcard_roundtrip() {
    let engine = DaemonEngine::new(DaemonConfig::default());
    engine
        .magic_dns()
        .register_peer("gateway-frankfurt", Ipv4Addr::new(100, 64, 0, 1), None);

    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let token = "test-release-bearer-token-256".to_string();
    let srv = engine.ws_server(addr, Some(token.clone()), false);
    tokio::spawn(async move {
        let _ = srv.run().await;
    });

    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    let url = format!("ws://127.0.0.1:{port}/api/v1/ws/control");

    // 1. Reject unauthenticated client
    assert!(tokio_tungstenite::connect_async(&url).await.is_err());

    // 2. Connect with Bearer token
    let mut req = url.into_client_request().unwrap();
    req.headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse().unwrap());
    let (ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("authenticated WS handshake");
    let (mut sink, mut rx) = ws.split();

    // 3. Receive initial snapshot Delta
    let first = rx.next().await.unwrap().unwrap();
    let Message::Binary(bin) = first else {
        panic!("expected binary postcard frame");
    };
    let frame: WsServerFrame = postcard::from_bytes(&bin).expect("decode initial snapshot");
    match frame {
        WsServerFrame::Delta(d) => assert_eq!(d.node_state, NodeState::Connected),
        other => panic!("expected Delta, got {other:?}"),
    }

    // 4. Send ResolveMagicDns command and verify Ack
    let cmd_bytes = postcard::to_allocvec(&ControlCommand::ResolveMagicDns {
        query: "gateway-frankfurt.mesh.oxide".into(),
    })
    .unwrap();
    sink.send(Message::Binary(cmd_bytes.into())).await.unwrap();

    let ack_msg = rx.next().await.unwrap().unwrap();
    let Message::Binary(ack_bin) = ack_msg else {
        panic!("expected binary Ack");
    };
    let ack_frame: WsServerFrame = postcard::from_bytes(&ack_bin).unwrap();
    match ack_frame {
        WsServerFrame::Ack(ack) => {
            assert!(ack.ok);
            assert!(
                ack.dns_resolution
                    .as_deref()
                    .unwrap_or("")
                    .contains("100.64.0.1")
            );
        }
        other => panic!("expected Ack, got {other:?}"),
    }

    // 5. Toggle tunnel off and verify updated Delta reflects Offline
    let off_bytes = postcard::to_allocvec(&ControlCommand::SetTunnelState { up: false }).unwrap();
    sink.send(Message::Binary(off_bytes.into())).await.unwrap();
    let mut saw_offline_delta = false;
    for _ in 0..8 {
        let msg = rx.next().await.unwrap().unwrap();
        if let Message::Binary(dbin) = msg {
            let f: WsServerFrame = postcard::from_bytes(&dbin).unwrap();
            if let WsServerFrame::Delta(d) = f
                && d.node_state == NodeState::Offline
            {
                saw_offline_delta = true;
                break;
            }
        }
    }
    assert!(saw_offline_delta, "expected Delta with NodeState::Offline");
}
