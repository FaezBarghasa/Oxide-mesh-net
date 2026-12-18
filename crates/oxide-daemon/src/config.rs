//! Configuration management for oxide-daemon

use oxide_core::NodeId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Static route configuration entry
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StaticRouteConfig {
    pub prefix: String,
    pub target_node: String,
    pub pmtu: Option<u16>,
}

/// Anti-DPI wire morphing & padding configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct MorphingConfig {
    pub enabled: bool,
    pub header_magic_init: u32,
    pub header_magic_response: u32,
    pub header_magic_data: u32,
    pub header_magic_keepalive: u32,
    pub junk_packet_count_min: u8,
    pub junk_packet_count_max: u8,
    pub junk_packet_size_min: u16,
    pub junk_packet_size_max: u16,
    pub handshake_padding_min: u16,
    pub handshake_padding_max: u16,
    pub payload_padding_boundary: u16,
}

impl Default for MorphingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            header_magic_init: 0xA4F2_D81B,
            header_magic_response: 0x7E3C_9104,
            header_magic_data: 0x5D82_AA39,
            header_magic_keepalive: 0x12C0_FFE8,
            junk_packet_count_min: 2,
            junk_packet_count_max: 5,
            junk_packet_size_min: 64,
            junk_packet_size_max: 512,
            handshake_padding_min: 40,
            handshake_padding_max: 280,
            payload_padding_boundary: 128,
        }
    }
}

/// Reality-style TLS 1.3 camouflage & active probe defense configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TlsCamouflageConfig {
    pub enabled: bool,
    pub sni_target: String,
    pub sni_port: u16,
    pub server_public_key: String,
    pub short_ids: Vec<String>,
    pub probe_defense_action: String,
    pub probe_fallback_target: String,
}

impl Default for TlsCamouflageConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            sni_target: "www.microsoft.com".into(),
            sni_port: 443,
            server_public_key: String::new(),
            short_ids: Vec::new(),
            probe_defense_action: "proxy_pass".into(),
            probe_fallback_target: "www.microsoft.com:443".into(),
        }
    }
}

/// TCP/IP ClientHello fragmentation configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FragmentationConfig {
    pub enabled: bool,
    pub sni_split_offset: usize,
    pub split_delay_ms: u64,
    pub force_ip_fragmentation: bool,
    pub fragment_mtu: u16,
}

impl Default for FragmentationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            sni_split_offset: 3,
            split_delay_ms: 4,
            force_ip_fragmentation: false,
            fragment_mtu: 1200,
        }
    }
}

/// UDP port hopping configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PortHoppingProfileConfig {
    pub enabled: bool,
    pub port_range_start: u16,
    pub port_range_end: u16,
    pub hop_interval_seconds: u64,
    pub synchronized_prng_seed: String,
}

impl Default for PortHoppingProfileConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port_range_start: 25000,
            port_range_end: 45000,
            hop_interval_seconds: 30,
            synchronized_prng_seed: String::new(),
        }
    }
}

/// Emergency TCP/WSS fallback configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TcpFallbackConfig {
    pub enabled: bool,
    pub auto_switch_on_udp_failure: bool,
    pub udp_failure_threshold_seconds: u64,
    pub encapsulation_mode: String,
    pub relay_host: String,
    pub relay_port: u16,
    pub relay_path: String,
    pub headers: HashMap<String, String>,
}

impl Default for TcpFallbackConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_switch_on_udp_failure: true,
            udp_failure_threshold_seconds: 8,
            encapsulation_mode: "websocket_tls".into(),
            relay_host: "127.0.0.1".into(),
            relay_port: 443,
            relay_path: "/ws/v1/telemetry".into(),
            headers: HashMap::new(),
        }
    }
}

/// Iranian / Edge CDN bridge configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CdnBridgeProfileConfig {
    pub enabled: bool,
    pub cdn_provider: String,
    pub edge_domain: String,
    pub edge_addr: Option<String>,
    pub custom_host_header: Option<String>,
    pub ws_path: String,
    pub use_tls: bool,
    pub port: u16,
}

impl Default for CdnBridgeProfileConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            cdn_provider: "cloudflare".into(),
            edge_domain: String::new(),
            edge_addr: None,
            custom_host_header: None,
            ws_path: "/ws/v1/telemetry".into(),
            use_tls: true,
            port: 443,
        }
    }
}

/// Grouped transport stealth & fallback profile
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct TransportProfileConfig {
    pub morphing: MorphingConfig,
    pub tls_camouflage: TlsCamouflageConfig,
    pub fragmentation: FragmentationConfig,
    pub port_hopping: PortHoppingProfileConfig,
    pub tcp_fallback: TcpFallbackConfig,
    pub cdn_bridge: CdnBridgeProfileConfig,
}

/// Anti-pollution DNS protection configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct DnsProtectionConfig {
    pub doh_direct_endpoints: Vec<String>,
    pub bootstraps: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct DnsProfileConfig {
    pub protection: DnsProtectionConfig,
}

/// Comprehensive configuration for oxide-daemon
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    pub node_id: NodeId,
    pub mesh_name: String,
    pub coordinator_url: Option<String>,
    pub tun_name: String,
    pub mtu: u16,
    pub listen_port: u16,
    pub enable_dns: bool,
    pub enable_mss_clamp: bool,
    pub socket_path: Option<PathBuf>,
    pub overlay_ipv4: std::net::Ipv4Addr,
    pub overlay_ipv6: std::net::Ipv6Addr,
    pub vhost_bind_addr: SocketAddr,
    pub static_routes: Vec<StaticRouteConfig>,
    pub transport: TransportProfileConfig,
    pub dns: DnsProfileConfig,
}

fn default_overlay_ipv4() -> std::net::Ipv4Addr {
    std::net::Ipv4Addr::new(100, 64, 0, 42)
}

fn default_overlay_ipv6() -> std::net::Ipv6Addr {
    std::net::Ipv6Addr::new(0xfd00, 0x001d, 0x000e, 0, 0, 0, 0, 0x0042)
}

fn default_vhost_bind() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8088))
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            node_id: NodeId::new(),
            mesh_name: "default".into(),
            coordinator_url: None,
            tun_name: "oxide0".into(),
            mtu: 1420,
            listen_port: 51820,
            enable_dns: true,
            enable_mss_clamp: true,
            socket_path: None,
            overlay_ipv4: default_overlay_ipv4(),
            overlay_ipv6: default_overlay_ipv6(),
            vhost_bind_addr: default_vhost_bind(),
            static_routes: Vec::new(),
            transport: TransportProfileConfig::default(),
            dns: DnsProfileConfig::default(),
        }
    }
}

impl DaemonConfig {
    /// Load configuration from either TOML or JSON file based on extension/content
    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        let p = path.as_ref();
        let content = std::fs::read_to_string(p)?;
        let is_toml = p
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("toml"))
            .unwrap_or(false);

        if is_toml {
            toml::from_str(&content)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        } else {
            match serde_json::from_str(&content) {
                Ok(cfg) => Ok(cfg),
                Err(_) => toml::from_str(&content)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
            }
        }
    }

    /// Save configuration to file (formats as TOML for .toml extension, otherwise JSON)
    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<(), std::io::Error> {
        let p = path.as_ref();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let is_toml = p
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("toml"))
            .unwrap_or(false);

        let content = if is_toml {
            toml::to_string_pretty(self)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
        } else {
            serde_json::to_string_pretty(self)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
        };

        std::fs::write(p, content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_daemon_config_serialization() {
        let config = DaemonConfig::default();
        let json = serde_json::to_string(&config).unwrap();
        let deserialized: DaemonConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(config.node_id, deserialized.node_id);
        assert_eq!(config.tun_name, deserialized.tun_name);
        assert_eq!(config.mtu, deserialized.mtu);
    }

    #[test]
    fn test_daemon_config_toml_roundtrip() {
        let config = DaemonConfig::default();
        let toml_str = toml::to_string_pretty(&config).unwrap();
        let deserialized: DaemonConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(config.node_id, deserialized.node_id);
        assert_eq!(config.listen_port, deserialized.listen_port);
        assert_eq!(config.mesh_name, deserialized.mesh_name);
    }

    #[test]
    fn test_sample_and_anti_dpi_profiles_parse() {
        let sample = include_str!("../../../config/daemon.sample.toml");
        let parsed_sample: DaemonConfig = toml::from_str(sample).expect("sample toml parses");
        assert_eq!(parsed_sample.mesh_name, "production-mesh");

        let anti_dpi = include_str!("../../../config/anti-dpi-profile.toml");
        let parsed_dpi: DaemonConfig = toml::from_str(anti_dpi).expect("anti-dpi toml parses");
        assert!(parsed_dpi.transport.morphing.enabled);
        assert!(parsed_dpi.transport.tls_camouflage.enabled);
        assert!(parsed_dpi.transport.fragmentation.enabled);
        assert!(parsed_dpi.transport.port_hopping.enabled);
        assert!(parsed_dpi.transport.tcp_fallback.enabled);
        assert_eq!(parsed_dpi.dns.protection.doh_direct_endpoints.len(), 3);
    }
}
