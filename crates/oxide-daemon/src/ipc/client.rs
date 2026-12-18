//! Async IPC Client for interacting with the oxide-daemon

use super::protocol::{
    DaemonStatusDto, IpcRequest, IpcResponse, PeerStatusDto, RouteEntryDto, read_frame, write_frame,
};
use super::socket::{DEFAULT_SOCKET_PATH, FALLBACK_SOCKET_PATH};
use std::io::{Error, ErrorKind};
use std::path::Path;
use tokio::net::UnixStream;

/// High-performance async IPC client for oxide-daemon
pub struct IpcClient {
    stream: UnixStream,
}

impl IpcClient {
    /// Connect to daemon Unix domain socket (with auto-fallback)
    pub async fn connect(custom_path: Option<&Path>) -> Result<Self, std::io::Error> {
        let stream = if let Some(path) = custom_path {
            UnixStream::connect(path).await?
        } else if Path::new(DEFAULT_SOCKET_PATH).exists() {
            match UnixStream::connect(DEFAULT_SOCKET_PATH).await {
                Ok(s) => s,
                Err(_) => UnixStream::connect(FALLBACK_SOCKET_PATH).await?,
            }
        } else {
            UnixStream::connect(FALLBACK_SOCKET_PATH).await?
        };

        Ok(Self { stream })
    }

    /// Send a request and wait for a response
    pub async fn send(&mut self, req: &IpcRequest) -> Result<IpcResponse, std::io::Error> {
        write_frame(&mut self.stream, req).await?;
        read_frame(&mut self.stream).await
    }

    /// Query daemon status
    pub async fn status(&mut self) -> Result<DaemonStatusDto, std::io::Error> {
        match self.send(&IpcRequest::Status).await? {
            IpcResponse::Status(dto) => Ok(dto),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Bring network up
    pub async fn up(&mut self, config_path: Option<String>) -> Result<String, std::io::Error> {
        match self.send(&IpcRequest::Up { config_path }).await? {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Bring network down
    pub async fn down(&mut self) -> Result<String, std::io::Error> {
        match self.send(&IpcRequest::Down).await? {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Query active routing table
    pub async fn routes(&mut self) -> Result<Vec<RouteEntryDto>, std::io::Error> {
        match self.send(&IpcRequest::Routes).await? {
            IpcResponse::Routes(routes) => Ok(routes),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Query connected peers
    pub async fn peers(&mut self) -> Result<Vec<PeerStatusDto>, std::io::Error> {
        match self.send(&IpcRequest::Peers).await? {
            IpcResponse::Peers(peers) => Ok(peers),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Reload ACL rules dynamically
    pub async fn acl_reload(
        &mut self,
        rules_json: Option<String>,
    ) -> Result<String, std::io::Error> {
        match self.send(&IpcRequest::AclReload { rules_json }).await? {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Ping daemon
    pub async fn ping(&mut self) -> Result<bool, std::io::Error> {
        match self.send(&IpcRequest::Ping).await? {
            IpcResponse::Pong => Ok(true),
            _ => Ok(false),
        }
    }

    /// Perform network diagnostic and NAT check
    pub async fn netcheck(&mut self) -> Result<super::protocol::NetcheckDto, std::io::Error> {
        match self.send(&IpcRequest::Netcheck).await? {
            IpcResponse::Netcheck(dto) => Ok(dto),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Set virtual host reverse proxy route for a domain/subdomain
    pub async fn set_vhost_route(
        &mut self,
        hostname: String,
        target_port: u16,
    ) -> Result<String, std::io::Error> {
        match self
            .send(&IpcRequest::SetVhostRoute {
                hostname,
                target_port,
            })
            .await?
        {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// List active virtual host reverse proxy routes
    pub async fn list_vhost_routes(
        &mut self,
    ) -> Result<Vec<super::protocol::VhostRouteDto>, std::io::Error> {
        match self.send(&IpcRequest::ListVhostRoutes).await? {
            IpcResponse::VhostRoutes(list) => Ok(list),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Register a local Oxide-Serve service
    pub async fn serve(
        &mut self,
        port: u16,
        alias: Option<String>,
    ) -> Result<String, std::io::Error> {
        match self.send(&IpcRequest::Serve { port, alias }).await? {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Register a public Oxide-Funnel ingress service
    pub async fn funnel(
        &mut self,
        port: u16,
        hostname: Option<String>,
    ) -> Result<String, std::io::Error> {
        match self.send(&IpcRequest::Funnel { port, hostname }).await? {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Initialize an Oxide-SSH PTY session
    pub async fn ssh_start(&mut self, target: String) -> Result<String, std::io::Error> {
        match self.send(&IpcRequest::SshStart { target }).await? {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Execute a command on a mesh peer via Oxide-SSH
    pub async fn ssh_exec(
        &mut self,
        target: String,
        command: String,
    ) -> Result<String, std::io::Error> {
        match self.send(&IpcRequest::SshExec { target, command }).await? {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Forward a local TCP port to an arbitrary remote port on a mesh peer over `/oxide/netstack/1`
    pub async fn ssh_tunnel(
        &mut self,
        target: String,
        local_port: u16,
        remote_port: u16,
    ) -> Result<String, std::io::Error> {
        match self
            .send(&IpcRequest::SshTunnel {
                target,
                local_port,
                remote_port,
            })
            .await?
        {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Close an active local Oxide-SSH TCP tunnel by bound local port
    pub async fn ssh_tunnel_close(&mut self, local_port: u16) -> Result<String, std::io::Error> {
        match self
            .send(&IpcRequest::SshTunnelClose { local_port })
            .await?
        {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Dial a mesh peer endpoint directly over QUIC
    pub async fn connect_peer(
        &mut self,
        node_id: String,
        endpoint: String,
    ) -> Result<String, std::io::Error> {
        match self
            .send(&IpcRequest::ConnectPeer { node_id, endpoint })
            .await?
        {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Queue a BLAKE3-verified Oxide-Drop file transfer
    pub async fn drop_send(
        &mut self,
        target: String,
        filename: String,
        payload: Vec<u8>,
        blake3_hex: String,
    ) -> Result<String, std::io::Error> {
        match self
            .send(&IpcRequest::DropSend {
                target,
                filename,
                payload,
                blake3_hex,
            })
            .await?
        {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }

    /// Resolve a domain via daemon MagicDNS
    pub async fn resolve_dns(&mut self, query: String) -> Result<String, std::io::Error> {
        match self.send(&IpcRequest::ResolveDns { query }).await? {
            IpcResponse::Success { message } => Ok(message),
            IpcResponse::Error { error } => Err(Error::other(error)),
            _ => Err(Error::new(ErrorKind::InvalidData, "Unexpected response")),
        }
    }
}
