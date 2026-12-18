//! Zero-Server P2P Gossip & Invite/Join Mesh Discovery

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use oxide_core::NodeId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;

/// Signed P2P peer announcement exchanged over QUIC or serverless rendezvous.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignedPeerAnnouncement {
    pub node_id: NodeId,
    pub endpoint: SocketAddr,
    pub overlay_ipv4: String,
    pub timestamp_secs: u64,
    pub ed25519_pub_hex: String,
    pub signature_hex: String,
}

impl SignedPeerAnnouncement {
    pub fn sign_new(
        node_id: NodeId,
        endpoint: SocketAddr,
        overlay_ipv4: impl Into<String>,
        timestamp_secs: u64,
        signing_key: &SigningKey,
    ) -> Self {
        let overlay_ipv4 = overlay_ipv4.into();
        let payload = format!("{node_id}|{endpoint}|{overlay_ipv4}|{timestamp_secs}");
        let sig = signing_key.sign(payload.as_bytes());
        Self {
            node_id,
            endpoint,
            overlay_ipv4,
            timestamp_secs,
            ed25519_pub_hex: hex::encode(signing_key.verifying_key().to_bytes()),
            signature_hex: hex::encode(sig.to_bytes()),
        }
    }

    pub fn verify(&self) -> bool {
        let Ok(pub_vec) = hex::decode(&self.ed25519_pub_hex) else {
            return false;
        };
        let Ok(sig_vec) = hex::decode(&self.signature_hex) else {
            return false;
        };
        let Ok(pub_arr): std::result::Result<[u8; 32], _> = pub_vec.try_into() else {
            return false;
        };
        let Ok(sig_arr): std::result::Result<[u8; 64], _> = sig_vec.try_into() else {
            return false;
        };
        let Ok(vk) = VerifyingKey::from_bytes(&pub_arr) else {
            return false;
        };
        let sig = Signature::from_bytes(&sig_arr);
        let payload = format!(
            "{}|{}|{}|{}",
            self.node_id, self.endpoint, self.overlay_ipv4, self.timestamp_secs
        );
        vk.verify(payload.as_bytes(), &sig).is_ok()
    }
}

/// Compact `bs58` serverless invite token (`oxide invite` / `oxide join`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MeshInviteToken {
    pub bootstrap_node: NodeId,
    pub bootstrap_endpoint: SocketAddr,
    pub worker_wss_url: Option<String>,
    pub mesh_name: String,
}

impl MeshInviteToken {
    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        format!("oxinv1_{}", bs58::encode(json).into_string())
    }

    pub fn decode(token: &str) -> Option<Self> {
        let body = token.strip_prefix("oxinv1_")?;
        let bytes = bs58::decode(body).into_vec().ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// Serverless peer gossip table keeping the freshest signed endpoint per peer.
#[derive(Debug, Default)]
pub struct GossipTable {
    peers: HashMap<NodeId, SignedPeerAnnouncement>,
}

impl GossipTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn merge(&mut self, ann: SignedPeerAnnouncement) -> bool {
        if !ann.verify() {
            return false;
        }
        if let Some(existing) = self.peers.get(&ann.node_id)
            && existing.timestamp_secs >= ann.timestamp_secs
        {
            return false;
        }
        self.peers.insert(ann.node_id, ann);
        true
    }

    pub fn peers(&self) -> Vec<SignedPeerAnnouncement> {
        self.peers.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_invite_token_roundtrip() {
        let inv = MeshInviteToken {
            bootstrap_node: NodeId::new(),
            bootstrap_endpoint: "203.0.113.10:51820".parse().unwrap(),
            worker_wss_url: Some("wss://oxide-worker.example.workers.dev/ws/v1/telemetry".into()),
            mesh_name: "serverless-mesh".into(),
        };
        let encoded = inv.encode();
        assert!(encoded.starts_with("oxinv1_"));
        let decoded = MeshInviteToken::decode(&encoded).unwrap();
        assert_eq!(decoded, inv);
    }

    #[test]
    fn test_signed_gossip_rejects_tampering() {
        let mut rng = rand::rng();
        let sk = SigningKey::generate(&mut rng);
        let node = NodeId::new();
        let mut ann = SignedPeerAnnouncement::sign_new(
            node,
            "198.51.100.2:51820".parse().unwrap(),
            "100.64.0.5",
            1_750_000_000,
            &sk,
        );
        assert!(ann.verify());

        let mut table = GossipTable::new();
        assert!(table.merge(ann.clone()));

        ann.overlay_ipv4 = "100.64.0.99".into();
        assert!(!ann.verify());
        assert!(!table.merge(ann));
    }
}
