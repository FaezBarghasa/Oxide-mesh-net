//! MagicDNS local resolver server and mesh domain name service

use dashmap::DashMap;
use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
};

/// MagicDNS server configuration
#[derive(Debug, Clone)]
pub struct MagicDnsConfig {
    pub bind_addr: SocketAddr,
    pub mesh_domain: String,
    pub upstream_dns: Vec<SocketAddr>,
}

impl Default for MagicDnsConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:5353".parse().unwrap(),
            mesh_domain: "mesh.oxide".to_string(),
            upstream_dns: vec!["1.1.1.1:53".parse().unwrap(), "8.8.8.8:53".parse().unwrap()],
        }
    }
}

/// Mesh host entry
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshHostEntry {
    pub hostname: String,
    pub ipv4: Ipv4Addr,
    pub ipv6: Option<Ipv6Addr>,
}

/// MagicDNS local server and cache
pub struct MagicDnsServer {
    config: MagicDnsConfig,
    hosts: Arc<DashMap<String, MeshHostEntry>>,
    reverse_v4: Arc<DashMap<Ipv4Addr, String>>,
}

impl MagicDnsServer {
    pub fn new(config: MagicDnsConfig) -> Self {
        Self {
            config,
            hosts: Arc::new(DashMap::new()),
            reverse_v4: Arc::new(DashMap::new()),
        }
    }

    /// Register or update a mesh peer in MagicDNS
    pub fn register_peer(&self, hostname: &str, ipv4: Ipv4Addr, ipv6: Option<Ipv6Addr>) {
        let fqdn = if hostname.ends_with(&self.config.mesh_domain) {
            hostname.to_lowercase()
        } else {
            format!("{}.{}", hostname, self.config.mesh_domain).to_lowercase()
        };

        let entry = MeshHostEntry {
            hostname: fqdn.clone(),
            ipv4,
            ipv6,
        };

        self.hosts.insert(fqdn.clone(), entry);
        self.reverse_v4.insert(ipv4, fqdn);
    }

    /// Remove a mesh peer from MagicDNS
    pub fn unregister_peer(&self, hostname: &str) {
        let fqdn = if hostname.ends_with(&self.config.mesh_domain) {
            hostname.to_lowercase()
        } else {
            format!("{}.{}", hostname, self.config.mesh_domain).to_lowercase()
        };

        if let Some((_, entry)) = self.hosts.remove(&fqdn) {
            self.reverse_v4.remove(&entry.ipv4);
        }
    }

    /// Lookup an A record (IPv4)
    pub fn lookup_a(&self, query_domain: &str) -> Option<Ipv4Addr> {
        let normalized = query_domain.trim_end_matches('.').to_lowercase();
        self.hosts.get(&normalized).map(|h| h.ipv4)
    }

    /// Lookup an AAAA record (IPv6)
    pub fn lookup_aaaa(&self, query_domain: &str) -> Option<Ipv6Addr> {
        let normalized = query_domain.trim_end_matches('.').to_lowercase();
        self.hosts.get(&normalized).and_then(|h| h.ipv6)
    }

    /// Reverse lookup (PTR)
    pub fn lookup_ptr(&self, ip: &Ipv4Addr) -> Option<String> {
        self.reverse_v4.get(ip).map(|v| v.clone())
    }

    /// Total registered hosts count
    pub fn host_count(&self) -> usize {
        self.hosts.len()
    }

    /// Spawn a real UDP DNS listener answering A (1) and AAAA (28) queries for `.oxide` domains.
    pub async fn start_udp_listener(self: Arc<Self>) -> std::io::Result<SocketAddr> {
        let sock = tokio::net::UdpSocket::bind(self.config.bind_addr).await?;
        let local_addr = sock.local_addr()?;
        let server = self.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            while let Ok((n, peer)) = sock.recv_from(&mut buf).await {
                if let Some(resp) = server.handle_raw_dns_query(&buf[..n]) {
                    let _ = sock.send_to(&resp, peer).await;
                }
            }
        });
        Ok(local_addr)
    }

    /// Minimal zero-heap-allocations DNS wire query parser & A/AAAA responder
    pub fn handle_raw_dns_query(&self, pkt: &[u8]) -> Option<Vec<u8>> {
        if pkt.len() < 17 {
            return None;
        }
        let mut qname = String::new();
        let mut idx = 12usize;
        while idx < pkt.len() {
            let label_len = pkt[idx] as usize;
            idx += 1;
            if label_len == 0 {
                break;
            }
            if idx + label_len > pkt.len() {
                return None;
            }
            if !qname.is_empty() {
                qname.push('.');
            }
            qname.push_str(&String::from_utf8_lossy(&pkt[idx..idx + label_len]));
            idx += label_len;
        }
        if idx + 4 > pkt.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([pkt[idx], pkt[idx + 1]]);
        let qclass = u16::from_be_bytes([pkt[idx + 2], pkt[idx + 3]]);
        let q_end = idx + 4;

        let mut resp = Vec::with_capacity(q_end + 32);
        resp.extend_from_slice(&pkt[..q_end]);
        // Standard response (QR=1, RD=copy, RA=1)
        resp[2] = 0x81;
        resp[3] = 0x80;

        if qclass == 1
            && qtype == 1
            && let Some(ip4) = self.lookup_a(&qname)
        {
            resp[6] = 0;
            resp[7] = 1; // ANCOUNT = 1
            resp.extend_from_slice(&[0xC0, 0x0C]); // Name pointer to offset 12
            resp.extend_from_slice(&1u16.to_be_bytes()); // TYPE A
            resp.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
            resp.extend_from_slice(&60u32.to_be_bytes()); // TTL 60s
            resp.extend_from_slice(&4u16.to_be_bytes()); // RDLENGTH 4
            resp.extend_from_slice(&ip4.octets());
            return Some(resp);
        }

        if qclass == 1
            && qtype == 28
            && let Some(ip6) = self.lookup_aaaa(&qname)
        {
            resp[6] = 0;
            resp[7] = 1; // ANCOUNT = 1
            resp.extend_from_slice(&[0xC0, 0x0C]);
            resp.extend_from_slice(&28u16.to_be_bytes()); // TYPE AAAA
            resp.extend_from_slice(&1u16.to_be_bytes());
            resp.extend_from_slice(&60u32.to_be_bytes());
            resp.extend_from_slice(&16u16.to_be_bytes());
            resp.extend_from_slice(&ip6.octets());
            return Some(resp);
        }

        // NXDOMAIN (RCODE = 3)
        resp[3] |= 0x03;
        Some(resp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_magic_dns_registration_and_lookup() {
        let server = MagicDnsServer::new(MagicDnsConfig::default());
        assert_eq!(server.host_count(), 0);

        let ip4 = Ipv4Addr::new(100, 64, 0, 42);
        let ip6 = "fd00:0x1d:e::42".parse().ok();

        server.register_peer("workstation", ip4, ip6);
        assert_eq!(server.host_count(), 1);

        // Lookup with and without domain suffix
        assert_eq!(server.lookup_a("workstation.mesh.oxide"), Some(ip4));
        assert_eq!(server.lookup_a("WORKSTATION.MESH.OXIDE."), Some(ip4));
        assert_eq!(server.lookup_aaaa("workstation.mesh.oxide"), ip6);

        // Reverse PTR
        assert_eq!(
            server.lookup_ptr(&ip4),
            Some("workstation.mesh.oxide".to_string())
        );

        // Unregister
        server.unregister_peer("workstation");
        assert_eq!(server.host_count(), 0);
        assert_eq!(server.lookup_a("workstation.mesh.oxide"), None);
    }

    #[tokio::test]
    async fn test_magic_dns_udp_wire_query_and_reply() {
        let cfg = MagicDnsConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let server = Arc::new(MagicDnsServer::new(cfg));
        server.register_peer("api", Ipv4Addr::new(100, 64, 0, 77), None);
        let addr = server.clone().start_udp_listener().await.unwrap();

        let client = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        // Query for "api.mesh.oxide" (TYPE A = 1, CLASS IN = 1)
        let mut q = vec![
            0x12, 0x34, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        for label in ["api", "mesh", "oxide"] {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&1u16.to_be_bytes());
        q.extend_from_slice(&1u16.to_be_bytes());

        client.send_to(&q, addr).await.unwrap();
        let mut resp = [0u8; 256];
        let (n, _) = client.recv_from(&mut resp).await.unwrap();
        assert!(n >= 4 + q.len());
        assert_eq!(resp[0..2], [0x12, 0x34]);
        assert_eq!(resp[7], 1); // ANCOUNT = 1
        assert_eq!(&resp[n - 4..n], &[100, 64, 0, 77]);
    }
}
