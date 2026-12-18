use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use worker::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PeerAnnouncement {
    node_id: String,
    mesh_name: String,
    endpoint: String,
    overlay_ipv4: String,
    updated_ms: u64,
}

#[durable_object]
pub struct MeshHub {
    state: State,
    peers: HashMap<String, PeerAnnouncement>,
}

impl DurableObject for MeshHub {
    fn new(state: State, _env: Env) -> Self {
        Self {
            state,
            peers: HashMap::new(),
        }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let url = req.url()?;
        match (req.method(), url.path()) {
            (Method::Get, "/ws/v1/telemetry") => {
                let upgrade = req.headers().get("Upgrade")?;
                if upgrade.as_deref() != Some("websocket") {
                    return Response::error("Expected Upgrade: websocket", 426);
                }
                let node_tag = req
                    .headers()
                    .get("X-Oxide-Auth")?
                    .and_then(|v| v.split('.').next().map(|s| s.to_string()))
                    .or_else(|| req.headers().get("X-Oxide-Node-Id").ok().flatten())
                    .unwrap_or_else(|| "anon".to_string());

                let pair = WebSocketPair::new()?;
                let server = pair.server;
                self.state
                    .accept_websocket_with_tags(&server, &[&node_tag]);
                Response::from_websocket(pair.client)
            }
            (Method::Post, "/api/v1/rendezvous") => {
                let ann: PeerAnnouncement = req.json().await?;
                let mut map: HashMap<String, PeerAnnouncement> = self
                    .state
                    .storage()
                    .get("peers")
                    .await
                    .unwrap_or_default();
                map.insert(ann.node_id.clone(), ann.clone());
                let _ = self.state.storage().put("peers", &map).await;
                let list: Vec<PeerAnnouncement> = map
                    .into_values()
                    .filter(|p| p.mesh_name == ann.mesh_name)
                    .collect();
                Response::from_json(&list)
            }
            (Method::Get, "/health") => Response::ok("oxide-worker ok"),
            _ => Response::error("Not Found", 404),
        }
    }

    async fn websocket_message(
        &self,
        _ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        if let WebSocketIncomingMessage::Binary(bin) = message {
            // 24-byte WSOX header: [magic(4B) | target_node_id(16B) | len(4B) | payload]
            if bin.len() >= 24 && &bin[..4] == b"WSOX" {
                let target_hex = format_node_tag(&bin[4..20]);
                for sock in self.state.get_websockets_with_tag(&target_hex) {
                    let _ = sock.send_with_bytes(&bin);
                }
            }
        }
        Ok(())
    }
}

fn format_node_tag(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[event(fetch)]
async fn main(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let namespace = env.durable_object("MESH_HUB")?;
    let id = namespace.id_from_name("global-mesh-hub")?;
    let stub = id.get_stub()?;
    stub.fetch_with_request(req).await
}
