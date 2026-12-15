use crate::{
    AppState,
    error::{CoordinatorError, Result},
};
use actix_web::{HttpResponse, Responder, get, post, web};
use oxide_core::{Endpoint, MeshName, NodeCapabilities, NodeId};
use oxide_crypto::keys::{DeviceIdentityPublicKey, SessionPublicKey};
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Deserialize)]
pub struct EnrollRequest {
    pub token: String,
    pub identity_pub: String, // Base58 encoded DeviceIdentityPublicKey
    pub session_pub: String,  // Base58 encoded SessionPublicKey
    pub proof_signature_hex: Option<String>, // Ed25519 signature over `token || ":" || session_pub`
    pub endpoints: Vec<Endpoint>,
    pub capabilities: NodeCapabilities,
    pub display_name: Option<String>,
}

#[derive(Serialize)]
pub struct EnrollResponse {
    pub node_id: NodeId,
    pub mesh_name: MeshName,
    pub overlay_ips: Vec<String>,
    pub token: String, // JWT token for subsequent auth
    pub config: EnrollConfig,
}

#[derive(Serialize)]
pub struct EnrollConfig {
    pub mqtt_endpoints: Vec<String>,
    pub stun_servers: Vec<String>,
    pub dns_servers: Vec<String>,
    pub mtu: u16,
    pub keepalive_interval: u64,
}

#[post("/enroll")]
pub async fn enroll(
    data: web::Data<AppState>,
    req: web::Json<EnrollRequest>,
) -> Result<impl Responder> {
    // Validate enrollment token
    let (mesh_name, capabilities) = data.auth.validate_enrollment_token(&req.token).await?;

    // Parse public keys and verify proof-of-possession if supplied
    let identity_pub = DeviceIdentityPublicKey::from_str(&req.identity_pub)
        .map_err(|_| CoordinatorError::Auth("Invalid identity public key".into()))?;
    let _session_pub = SessionPublicKey::from_str(&req.session_pub)
        .map_err(|_| CoordinatorError::Auth("Invalid session public key".into()))?;

    if let Some(sig_hex) = &req.proof_signature_hex {
        let sig_bytes = hex::decode(sig_hex)
            .map_err(|_| CoordinatorError::Auth("Invalid proof signature hex".into()))?;
        let arr: [u8; 64] = sig_bytes
            .try_into()
            .map_err(|_| CoordinatorError::Auth("Invalid proof signature length".into()))?;
        let sig = oxide_crypto::keys::DeviceSignature::from_bytes(&arr)
            .map_err(|_| CoordinatorError::Auth("Malformed proof signature".into()))?;
        let challenge = format!("{}:{}", req.token, req.session_pub);
        data.auth
            .verify_device_signature(&identity_pub, challenge.as_bytes(), &sig)?;
    }

    // Deterministically bind NodeId to the Ed25519 identity key
    let node_id = identity_pub.derive_node_id();

    // Allocate unique CGNAT overlay IP from 100.64.0.0/10 IPAM
    let assigned_ip = data.allocate_overlay_ipv4();
    let overlay_ips = vec![assigned_ip.to_string()];

    // Generate JWT token
    let jwt_token = data
        .auth
        .generate_token(node_id, &mesh_name.parse().unwrap(), capabilities)?;

    // Store node metadata
    let metadata = oxide_protocol::topics::NodeMetadata {
        node_id,
        display_name: req.display_name.clone(),
        os: "unknown".into(),
        arch: "unknown".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        tags: vec![],
    };
    data.storage.set_node_metadata(&metadata).await?;

    let response = EnrollResponse {
        node_id,
        mesh_name: mesh_name.parse().unwrap(),
        overlay_ips,
        token: jwt_token,
        config: EnrollConfig {
            mqtt_endpoints: vec!["mqtt://coordinator:1883".into()],
            stun_servers: vec!["stun://stun.l.google.com:19302".into()],
            dns_servers: vec!["100.100.100.100".into()],
            mtu: 1500,
            keepalive_interval: 10,
        },
    };

    Ok(HttpResponse::Ok().json(response))
}

#[derive(Deserialize)]
pub struct ReenrollRequest {
    pub node_id: NodeId,
    pub session_pub: String,
}

#[post("/reenroll")]
pub async fn reenroll(
    data: web::Data<AppState>,
    req: web::Json<ReenrollRequest>,
) -> Result<impl Responder> {
    // Validate node exists
    let _metadata = data
        .storage
        .get_node_metadata(&req.node_id)
        .await?
        .ok_or(CoordinatorError::Auth("Node not found".into()))?;

    // Parse new session key
    let _session_pub = SessionPublicKey::from_str(&req.session_pub)
        .map_err(|_| CoordinatorError::Auth("Invalid session public key".into()))?;

    // Generate new JWT token
    let jwt_token = data
        .auth
        .generate_token(req.node_id, &data.mesh_name, vec!["node".into()])?;

    Ok(HttpResponse::Ok().json(serde_json::json!({
        "token": jwt_token,
    })))
}

#[get("/enrollment-token")]
pub async fn create_enrollment_token(
    data: web::Data<AppState>,
    query: web::Query<CreateTokenQuery>,
) -> Result<impl Responder> {
    let token = data
        .auth
        .create_enrollment_token(
            data.mesh_name.to_string(),
            query.capabilities.clone().unwrap_or_default(),
            query.ttl.map(std::time::Duration::from_secs),
        )
        .await;

    Ok(HttpResponse::Ok().json(serde_json::json!({ "token": token })))
}

#[derive(Deserialize)]
pub struct CreateTokenQuery {
    pub capabilities: Option<Vec<String>>,
    pub ttl: Option<u64>,
}

pub fn configure_enrollment_routes(cfg: &mut web::ServiceConfig) {
    cfg.service(enroll)
        .service(reenroll)
        .service(create_enrollment_token);
}
