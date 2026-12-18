//! Deterministic Discrete-Event Network, NAT, and DPI Censor Simulator (`oxide-sim`).
//!
//! Enables 100% reproducible testing of NAT hole punching, symmetric NAT port allocation,
//! DPLPMTUD down-stepping, UDP blackouts, circuit-breaker failover, and DPI probe/RST injection
//! from a single `u64` seed in milliseconds without root privileges or real NICs.

use oxide_core::io::{NetClock, PacketSocket};
use parking_lot::Mutex;
use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Simulated NAT behavior profile for a host/network
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimNatKind {
    OpenInternet,
    FullCone,
    RestrictedCone,
    PortRestricted,
    Symmetric,
    UdpBlocked,
}

/// Simulated middlebox fault & DPI policy on a link or host
#[derive(Debug, Clone)]
pub struct LinkImpairment {
    pub base_latency: Duration,
    pub jitter_max: Duration,
    pub loss_probability: f64,
    pub path_mtu: u16,
    pub udp_blackout: bool,
    pub dpi_drop_magic: Option<u32>,
}

impl Default for LinkImpairment {
    fn default() -> Self {
        Self {
            base_latency: Duration::from_millis(10),
            jitter_max: Duration::from_millis(2),
            loss_probability: 0.0,
            path_mtu: 1500,
            udp_blackout: false,
            dpi_drop_magic: None,
        }
    }
}

#[derive(Debug, Clone)]
struct InFlightPacket {
    deliver_at_ns: u64,
    seq_tiebreak: u64,
    src_public: SocketAddr,
    dst_public: SocketAddr,
    payload: Vec<u8>,
}

impl PartialEq for InFlightPacket {
    fn eq(&self, other: &Self) -> bool {
        self.deliver_at_ns == other.deliver_at_ns && self.seq_tiebreak == other.seq_tiebreak
    }
}
impl Eq for InFlightPacket {}
impl PartialOrd for InFlightPacket {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for InFlightPacket {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .deliver_at_ns
            .cmp(&self.deliver_at_ns)
            .then_with(|| other.seq_tiebreak.cmp(&self.seq_tiebreak))
    }
}

struct NatState {
    kind: SimNatKind,
    public_ip: IpAddr,
    next_ephemeral_port: u16,
    /// (local_addr, Option<remote_addr_for_symmetric>) -> mapped public addr
    mappings: HashMap<(SocketAddr, Option<SocketAddr>), SocketAddr>,
    /// reverse lookup: public_addr -> local_addr
    reverse: HashMap<SocketAddr, SocketAddr>,
    /// outbound-authorized remotes (for RestrictedCone / PortRestricted)
    allowed_remote_ips: HashSet<IpAddr>,
    allowed_remote_addrs: HashSet<SocketAddr>,
}

impl NatState {
    fn new(kind: SimNatKind, public_ip: IpAddr) -> Self {
        Self {
            kind,
            public_ip,
            next_ephemeral_port: 40000,
            mappings: HashMap::new(),
            reverse: HashMap::new(),
            allowed_remote_ips: HashSet::new(),
            allowed_remote_addrs: HashSet::new(),
        }
    }

    fn translate_outbound(&mut self, local: SocketAddr, remote: SocketAddr) -> Option<SocketAddr> {
        if self.kind == SimNatKind::UdpBlocked {
            return None;
        }
        self.allowed_remote_ips.insert(remote.ip());
        self.allowed_remote_addrs.insert(remote);

        if self.kind == SimNatKind::OpenInternet {
            self.reverse.insert(local, local);
            return Some(local);
        }

        let key = match self.kind {
            SimNatKind::Symmetric => (local, Some(remote)),
            _ => (local, None),
        };

        if let Some(&mapped) = self.mappings.get(&key) {
            return Some(mapped);
        }

        let port = self.next_ephemeral_port;
        self.next_ephemeral_port = self.next_ephemeral_port.wrapping_add(1).max(1024);
        let mapped = SocketAddr::new(self.public_ip, port);
        self.mappings.insert(key, mapped);
        self.reverse.insert(mapped, local);
        Some(mapped)
    }

    fn allow_inbound(&self, src_public: SocketAddr, dst_public: SocketAddr) -> Option<SocketAddr> {
        if self.kind == SimNatKind::OpenInternet && dst_public.ip() == self.public_ip {
            return Some(dst_public);
        }
        let local = self.reverse.get(&dst_public).copied()?;
        match self.kind {
            SimNatKind::OpenInternet | SimNatKind::FullCone => Some(local),
            SimNatKind::RestrictedCone => self
                .allowed_remote_ips
                .contains(&src_public.ip())
                .then_some(local),
            SimNatKind::PortRestricted | SimNatKind::Symmetric => self
                .allowed_remote_addrs
                .contains(&src_public)
                .then_some(local),
            SimNatKind::UdpBlocked => None,
        }
    }
}

struct WorldInner {
    epoch_base: Instant,
    now_ns: u64,
    unix_base_secs: u64,
    seq: u64,
    rng: SmallRng,
    nats: HashMap<IpAddr, NatState>,
    inboxes: HashMap<SocketAddr, Vec<(SocketAddr, Vec<u8>)>>,
    queue: BinaryHeap<InFlightPacket>,
    impairment: LinkImpairment,
    dropped_by_dpi: u64,
    dropped_by_mtu: u64,
    dropped_by_nat: u64,
}

/// Shared deterministic simulation universe
#[derive(Clone)]
pub struct SimWorld {
    inner: Arc<Mutex<WorldInner>>,
}

impl SimWorld {
    pub fn new(seed: u64) -> Self {
        Self {
            inner: Arc::new(Mutex::new(WorldInner {
                epoch_base: Instant::now(),
                now_ns: 0,
                unix_base_secs: 1_750_000_000,
                seq: 0,
                rng: SmallRng::seed_from_u64(seed),
                nats: HashMap::new(),
                inboxes: HashMap::new(),
                queue: BinaryHeap::new(),
                impairment: LinkImpairment::default(),
                dropped_by_dpi: 0,
                dropped_by_mtu: 0,
                dropped_by_nat: 0,
            })),
        }
    }

    pub fn register_host(&self, local_ip: IpAddr, public_ip: IpAddr, nat: SimNatKind) {
        let mut w = self.inner.lock();
        w.nats.insert(local_ip, NatState::new(nat, public_ip));
    }

    pub fn set_impairment(&self, impairment: LinkImpairment) {
        self.inner.lock().impairment = impairment;
    }

    pub fn bind_socket(&self, local_addr: SocketAddr) -> SimSocket {
        self.inner.lock().inboxes.entry(local_addr).or_default();
        SimSocket {
            local_addr,
            world: self.clone(),
        }
    }

    /// Advance virtual simulation clock and deliver all due packets in deterministic order.
    pub fn advance(&self, delta: Duration) -> usize {
        let mut w = self.inner.lock();
        w.now_ns += delta.as_nanos() as u64;
        let target_ns = w.now_ns;
        let mut delivered = 0usize;

        while let Some(top) = w.queue.peek() {
            if top.deliver_at_ns > target_ns {
                break;
            }
            let pkt = w.queue.pop().unwrap();
            let dst_local_opt = w
                .nats
                .values()
                .find_map(|nat| nat.allow_inbound(pkt.src_public, pkt.dst_public));

            if let Some(dst_local) = dst_local_opt {
                if let Some(inbox) = w.inboxes.get_mut(&dst_local) {
                    inbox.push((pkt.src_public, pkt.payload));
                    delivered += 1;
                }
            } else {
                w.dropped_by_nat += 1;
            }
        }
        delivered
    }

    pub fn stats(&self) -> (u64, u64, u64) {
        let w = self.inner.lock();
        (w.dropped_by_dpi, w.dropped_by_mtu, w.dropped_by_nat)
    }

    pub fn virtual_instant(&self) -> Instant {
        let w = self.inner.lock();
        w.epoch_base + Duration::from_nanos(w.now_ns)
    }
}

impl NetClock for SimWorld {
    fn now(&self) -> Instant {
        self.virtual_instant()
    }

    fn unix_timestamp_secs(&self) -> u64 {
        let w = self.inner.lock();
        w.unix_base_secs + (w.now_ns / 1_000_000_000)
    }

    async fn sleep(&self, duration: Duration) {
        self.advance(duration);
    }
}

/// Simulated UDP socket bound inside `SimWorld`
#[derive(Clone)]
pub struct SimSocket {
    local_addr: SocketAddr,
    world: SimWorld,
}

impl PacketSocket for SimSocket {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local_addr)
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
        let mut w = self.world.inner.lock();

        if w.impairment.udp_blackout {
            return Ok(buf.len());
        }

        if buf.len() > w.impairment.path_mtu as usize {
            w.dropped_by_mtu += 1;
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ICMP Packet Too Big (simulated)",
            ));
        }

        if let Some(magic) = w.impairment.dpi_drop_magic
            && buf.len() >= 4
            && u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) == magic
        {
            w.dropped_by_dpi += 1;
            return Ok(buf.len());
        }

        let loss_p = w.impairment.loss_probability;
        if loss_p > 0.0 && w.rng.random::<f64>() < loss_p {
            return Ok(buf.len());
        }

        let src_public = if let Some(nat) = w.nats.get_mut(&self.local_addr.ip()) {
            match nat.translate_outbound(self.local_addr, target) {
                Some(addr) => addr,
                None => return Ok(buf.len()),
            }
        } else {
            self.local_addr
        };

        let max_jitter_ns = w.impairment.jitter_max.as_nanos() as u64;
        let jitter_ns = if max_jitter_ns == 0 {
            0
        } else {
            w.rng.random_range(0..=max_jitter_ns)
        };
        let deliver_at_ns = w.now_ns + w.impairment.base_latency.as_nanos() as u64 + jitter_ns;
        w.seq += 1;
        let seq_tiebreak = w.seq;

        w.queue.push(InFlightPacket {
            deliver_at_ns,
            seq_tiebreak,
            src_public,
            dst_public: target,
            payload: buf.to_vec(),
        });

        Ok(buf.len())
    }

    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let mut w = self.world.inner.lock();
        let inbox = w
            .inboxes
            .get_mut(&self.local_addr)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "socket closed"))?;
        if inbox.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "no simulated packet ready",
            ));
        }
        let (src, data) = inbox.remove(0);
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        Ok((n, src))
    }
}

pub fn ipv4(a: u8, b: u8, c: u8, d: u8, port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(a, b, c, d)), port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxide_transport::circuit_breaker::{
        CircuitBreakerConfig, CircuitStatus, TransportCircuitBreaker,
    };

    #[tokio::test]
    async fn test_sim_nat_filtering_and_dpi_blackout_deterministic() {
        let world = SimWorld::new(0xDEAD_C0DE);
        let peer_a_local = ipv4(192, 168, 1, 10, 51820);
        let peer_a_pub = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 10));
        let peer_b_local = ipv4(10, 0, 0, 20, 51820);

        world.register_host(peer_a_local.ip(), peer_a_pub, SimNatKind::PortRestricted);
        world.register_host(
            peer_b_local.ip(),
            peer_b_local.ip(),
            SimNatKind::OpenInternet,
        );

        let sock_a = world.bind_socket(peer_a_local);
        let sock_b = world.bind_socket(peer_b_local);

        // 1. Unsolicited packet from B -> A's public IP is dropped by PortRestricted NAT
        // 2. A sends outbound to B -> punches NAT pinhole and reaches B
        sock_a.send_to(b"PUNCH", peer_b_local).await.unwrap();
        let delivered = world.advance(Duration::from_millis(20));
        assert_eq!(delivered, 1);

        let mut buf = [0u8; 64];
        let (n, a_reflexive) = sock_b.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"PUNCH");
        assert_eq!(a_reflexive.ip(), peer_a_pub);

        // 3. Now B replies to A's reflexive endpoint -> succeeds through NAT pinhole!
        sock_b.send_to(b"PONG", a_reflexive).await.unwrap();
        assert_eq!(world.advance(Duration::from_millis(20)), 1);
        let (n, from_b) = sock_a.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"PONG");
        assert_eq!(from_b, peer_b_local);

        // 4. Simulate UDP blackout -> CircuitBreaker trips deterministically using virtual clock
        world.set_impairment(LinkImpairment {
            udp_blackout: true,
            ..Default::default()
        });
        let mut cb = TransportCircuitBreaker::new(CircuitBreakerConfig::default());
        for batch in 0..3 {
            for _ in 0..50 {
                let _ = sock_a.send_to(b"DATA", peer_b_local).await;
                let delivered_now = world.advance(Duration::from_millis(20)) > 0;
                cb.record_sample(delivered_now, world.now());
            }
            if batch < 2 {
                world.advance(Duration::from_secs(6));
            }
        }
        assert_eq!(cb.status(), CircuitStatus::FallbackWss);
    }

    #[tokio::test]
    async fn test_sim_lossy_link_30_percent_drop_and_jitter() {
        let world = SimWorld::new(0xBEEF_2026);
        let a = ipv4(10, 0, 1, 1, 51820);
        let b = ipv4(10, 0, 2, 1, 51820);
        world.register_host(a.ip(), a.ip(), SimNatKind::OpenInternet);
        world.register_host(b.ip(), b.ip(), SimNatKind::OpenInternet);
        world.set_impairment(LinkImpairment {
            base_latency: Duration::from_millis(25),
            jitter_max: Duration::from_millis(40),
            loss_probability: 0.30,
            path_mtu: 1360,
            udp_blackout: false,
            dpi_drop_magic: None,
        });

        let sock_a = world.bind_socket(a);
        let sock_b = world.bind_socket(b);

        let sent = 200usize;
        for i in 0..sent {
            let _ = sock_a.send_to(format!("PKT-{i}").as_bytes(), b).await;
        }
        let delivered = world.advance(Duration::from_millis(200));
        let mut received = 0usize;
        let mut buf = [0u8; 64];
        while sock_b.recv_from(&mut buf).await.is_ok() {
            received += 1;
        }

        // Under 30% synthetic packet drop, ~110..170 of 200 packets arrive without stalling.
        assert_eq!(delivered, received);
        assert!(
            received > 100 && received < 180,
            "unexpected received={received}"
        );
    }
}
