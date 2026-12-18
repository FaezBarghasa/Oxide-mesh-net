//! Actix Web WebSocket Reverse-Tunnel Fallback Handler (/ws/v1/telemetry)
//!
//! Provides seamless fallback data transport disguised as standard browser telemetry
//! with authentic HTTP headers and binary WebSocket packet encapsulation.

use actix_web::{HttpRequest, HttpResponse, web};
use actix_ws::Message;
use futures_util::StreamExt;
use oxide_core::NodeId;
use oxide_protocol::wire::{PreParseVerdict, WirePacket, pre_parse_packet};
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

/// Global coordinator WebSocket relay broker mapping `NodeId -> outbound packet channel`.
#[derive(Default)]
pub struct RelayBroker {
    peers: dashmap::DashMap<NodeId, mpsc::Sender<Vec<u8>>>,
}

impl RelayBroker {
    pub fn register(&self, node_id: NodeId) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel(256);
        self.peers.insert(node_id, tx);
        rx
    }

    pub fn unregister(&self, node_id: &NodeId) {
        self.peers.remove(node_id);
    }

    pub fn forward(&self, target: &NodeId, frame: Vec<u8>) -> bool {
        if let Some(tx) = self.peers.get(target) {
            tx.try_send(frame).is_ok()
        } else {
            false
        }
    }
}

/// Verify `X-Oxide-Auth` header (`<node_id>.<unix_ts>.<pub_hex>.<sig_hex>`).
fn verify_ws_auth_header(header: &str, max_skew_secs: u64) -> Option<NodeId> {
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

/// WebSocket Fallback Tunnel endpoint disguised as telemetry stream
pub async fn ws_telemetry_tunnel(
    req: HttpRequest,
    body: web::Payload,
    broker: Option<web::Data<Arc<RelayBroker>>>,
) -> Result<HttpResponse, actix_web::Error> {
    let (response, mut session, mut msg_stream) = actix_ws::handle(&req, body)?;
    let peer_node_id = req
        .headers()
        .get("X-Oxide-Auth")
        .and_then(|v| v.to_str().ok())
        .and_then(|h| verify_ws_auth_header(h, 60))
        .or_else(|| {
            req.headers()
                .get("X-Oxide-Node-Id")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<NodeId>().ok())
        });

    debug!(
        "WSS Telemetry reverse-tunnel established from {} (node={:?})",
        req.peer_addr().map(|a| a.to_string()).unwrap_or_default(),
        peer_node_id
    );

    let mut outbound_rx = match (&broker, peer_node_id) {
        (Some(b), Some(id)) => Some(b.register(id)),
        _ => None,
    };

    actix_rt::spawn(async move {
        loop {
            tokio::select! {
                maybe_msg = msg_stream.next() => {
                    let Some(Ok(msg)) = maybe_msg else { break; };
                    match msg {
                        Message::Binary(bin) => {
                            // Support both 24B WSOX relay-framed packets and raw WirePacket frames
                            if bin.len() >= 24 && &bin[..4] == b"WSOX" {
                                if let Ok(target_bytes) = <[u8; 16]>::try_from(&bin[4..20]) {
                                    let target = NodeId::from_bytes(target_bytes);
                                    if let Some(ref b) = broker {
                                        let _ = b.forward(&target, bin.to_vec());
                                    }
                                }
                                continue;
                            }
                            match pre_parse_packet(&bin) {
                                PreParseVerdict::ValidData { packet_id, payload_len }
                                | PreParseVerdict::ValidControl { packet_id, payload_len } => {
                                    debug!("WSS Tunnel received valid frame (ID: {}, Len: {})", packet_id, payload_len);
                                    let _ = WirePacket::from_bytes(&bin);
                                }
                                PreParseVerdict::JunkIgnored => debug!("WSS Tunnel dropped junk frame"),
                                PreParseVerdict::Malformed => warn!("WSS Tunnel dropped malformed frame"),
                            }
                        }
                        Message::Text(txt) => {
                            if txt.contains("ping") {
                                let _ = session.text(r#"{"status":"ok","type":"telemetry_ack"}"#).await;
                            }
                        }
                        Message::Ping(bytes) => {
                            let _ = session.pong(&bytes).await;
                        }
                        Message::Close(reason) => {
                            info!("WSS Tunnel closed by peer: {:?}", reason);
                            break;
                        }
                        _ => {}
                    }
                }
                maybe_out = async {
                    match outbound_rx.as_mut() {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    let Some(frame) = maybe_out else { break; };
                    if session.binary(frame).await.is_err() {
                        break;
                    }
                }
            }
        }
        if let (Some(b), Some(id)) = (broker, peer_node_id) {
            b.unregister(&id);
        }
    });

    Ok(response)
}

/// Configure tunnel routes
pub fn configure_tunnel_routes(cfg: &mut web::ServiceConfig) {
    cfg.service(web::resource("/ws/v1/telemetry").route(web::get().to(ws_telemetry_tunnel)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{App, test};

    #[actix_rt::test]
    async fn test_ws_telemetry_tunnel_route_registration() {
        let app = test::init_service(App::new().configure(configure_tunnel_routes)).await;

        let req = test::TestRequest::get()
            .uri("/ws/v1/telemetry")
            .to_request();

        let resp = test::call_service(&app, req).await;
        // Non-websocket upgrade GET returns 400 Bad Request
        assert_eq!(resp.status(), actix_web::http::StatusCode::BAD_REQUEST);
    }
}
