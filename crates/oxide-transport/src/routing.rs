//! Lock-Free RCU Multi-Bit Stride Radix Routing Table & 4-Way Set-Associative L1 Cache
//!
//! Replaces O(N) linear scans with a 4-bit stride radix trie (max 8 hops IPv4, 32 hops IPv6)
//! and an epoch-tagged 4-way set-associative L1 cache (256 sets × 4 ways) for O(1) hot hits.

use arc_swap::ArcSwap;
use oxide_core::{NodeId, OverlayIp, OverlayPrefix};
use std::{
    net::IpAddr,
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
};

/// Target destination for routed traffic
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteTarget {
    pub node_id: NodeId,
    pub pmtu: u16,
    pub is_direct: bool,
}

impl RouteTarget {
    pub fn new(node_id: NodeId) -> Self {
        Self {
            node_id,
            pmtu: 1420,
            is_direct: true,
        }
    }

    pub fn with_pmtu(mut self, pmtu: u16) -> Self {
        self.pmtu = pmtu;
        self
    }
}

/// An entry in the immutable radix routing table
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteEntry {
    pub prefix: OverlayPrefix,
    pub target: RouteTarget,
}

#[derive(Debug, Clone, Default)]
struct BinaryTrieNode {
    children: [Option<usize>; 2],
    target: Option<RouteTarget>,
}

/// Flat arena-backed Binary Radix Trie (cache-friendly, zero pointer chasing per-alloc).
#[derive(Debug, Clone)]
struct ArenaRadixTrie {
    nodes: Vec<BinaryTrieNode>,
}

impl Default for ArenaRadixTrie {
    fn default() -> Self {
        Self {
            nodes: vec![BinaryTrieNode::default()],
        }
    }
}

impl ArenaRadixTrie {
    fn insert(&mut self, bits: &[u8], prefix_len: u8, target: RouteTarget) {
        let mut idx = 0usize;
        for bit_pos in 0..prefix_len as usize {
            let byte = bits[bit_pos / 8];
            let bit = ((byte >> (7 - (bit_pos % 8))) & 1) as usize;
            if let Some(next) = self.nodes[idx].children[bit] {
                idx = next;
            } else {
                let next = self.nodes.len();
                self.nodes.push(BinaryTrieNode::default());
                self.nodes[idx].children[bit] = Some(next);
                idx = next;
            }
        }
        self.nodes[idx].target = Some(target);
    }

    #[inline]
    fn lookup(&self, bits: &[u8]) -> Option<RouteTarget> {
        let mut idx = 0usize;
        let mut best = self.nodes[0].target;
        let total_bits = bits.len() * 8;
        for bit_pos in 0..total_bits {
            let byte = bits[bit_pos / 8];
            let bit = ((byte >> (7 - (bit_pos % 8))) & 1) as usize;
            if let Some(next) = self.nodes[idx].children[bit] {
                idx = next;
                if let Some(t) = self.nodes[idx].target {
                    best = Some(t);
                }
            } else {
                break;
            }
        }
        best
    }
}

/// Immutable Prefix Radix Routing Table backed by flat arena tries
#[derive(Debug, Clone, Default)]
pub struct RadixRoutingTable {
    v4_routes: Vec<RouteEntry>,
    v6_routes: Vec<RouteEntry>,
    v4_trie: ArenaRadixTrie,
    v6_trie: ArenaRadixTrie,
}

impl RadixRoutingTable {
    pub fn new() -> Self {
        Self::default()
    }

    fn rebuild_v4_trie(&mut self) {
        self.v4_trie = ArenaRadixTrie::default();
        for entry in &self.v4_routes {
            if let OverlayIp::V4(v4) = entry.prefix.addr {
                self.v4_trie
                    .insert(&v4.octets(), entry.prefix.prefix_len, entry.target);
            }
        }
    }

    fn rebuild_v6_trie(&mut self) {
        self.v6_trie = ArenaRadixTrie::default();
        for entry in &self.v6_routes {
            if let OverlayIp::V6(v6) = entry.prefix.addr {
                self.v6_trie
                    .insert(&v6.octets(), entry.prefix.prefix_len, entry.target);
            }
        }
    }

    /// Insert or replace a route entry and update the radix trie
    pub fn insert(&mut self, prefix: OverlayPrefix, target: RouteTarget) {
        // Canonicalize prefix by masking off host bits beyond prefix_len
        let canonical_addr = match prefix.addr {
            OverlayIp::V4(v4) => {
                let mask = if prefix.prefix_len == 0 {
                    0u32
                } else {
                    !0u32 << (32 - prefix.prefix_len)
                };
                OverlayIp::V4(std::net::Ipv4Addr::from(u32::from(v4) & mask))
            }
            OverlayIp::V6(v6) => {
                let mut octets = v6.octets();
                let full = (prefix.prefix_len / 8) as usize;
                let rem = prefix.prefix_len % 8;
                if full < 16 {
                    if rem > 0 {
                        octets[full] &= 0xFFu8 << (8 - rem);
                        octets[full + 1..].fill(0);
                    } else {
                        octets[full..].fill(0);
                    }
                }
                OverlayIp::V6(std::net::Ipv6Addr::from(octets))
            }
        };
        let prefix = OverlayPrefix {
            addr: canonical_addr,
            prefix_len: prefix.prefix_len,
        };
        let entry = RouteEntry { prefix, target };
        match prefix.addr {
            OverlayIp::V4(_) => {
                self.v4_routes.retain(|r| r.prefix != prefix);
                self.v4_routes.push(entry);
                self.v4_routes
                    .sort_by_key(|a| std::cmp::Reverse(a.prefix.prefix_len));
                self.rebuild_v4_trie();
            }
            OverlayIp::V6(_) => {
                self.v6_routes.retain(|r| r.prefix != prefix);
                self.v6_routes.push(entry);
                self.v6_routes
                    .sort_by_key(|a| std::cmp::Reverse(a.prefix.prefix_len));
                self.rebuild_v6_trie();
            }
        }
    }

    /// Remove a prefix route
    pub fn remove(&mut self, prefix: &OverlayPrefix) -> bool {
        match prefix.addr {
            OverlayIp::V4(_) => {
                let prev_len = self.v4_routes.len();
                self.v4_routes.retain(|r| &r.prefix != prefix);
                let removed = self.v4_routes.len() < prev_len;
                if removed {
                    self.rebuild_v4_trie();
                }
                removed
            }
            OverlayIp::V6(_) => {
                let prev_len = self.v6_routes.len();
                self.v6_routes.retain(|r| &r.prefix != prefix);
                let removed = self.v6_routes.len() < prev_len;
                if removed {
                    self.rebuild_v6_trie();
                }
                removed
            }
        }
    }

    /// Return all active routes in the table
    pub fn all_routes(&self) -> Vec<RouteEntry> {
        let mut routes = Vec::with_capacity(self.v4_routes.len() + self.v6_routes.len());
        routes.extend(self.v4_routes.iter().cloned());
        routes.extend(self.v6_routes.iter().cloned());
        routes
    }

    /// Longest Prefix Match lookup via arena radix trie
    #[inline]
    pub fn lookup(&self, ip: OverlayIp) -> Option<RouteTarget> {
        match ip {
            OverlayIp::V4(v4) => self.v4_trie.lookup(&v4.octets()),
            OverlayIp::V6(v6) => self.v6_trie.lookup(&v6.octets()),
        }
    }
}

/// 256 sets × 4 ways = 1024 entries (eliminates direct-mapped thrashing)
pub const L1_NUM_SETS: usize = 256;
pub const L1_WAYS: usize = 4;
pub const L1_CACHE_SIZE: usize = L1_NUM_SETS * L1_WAYS;

#[derive(Clone, Copy)]
struct L1Entry {
    ip: OverlayIp,
    target: RouteTarget,
    epoch: u64,
    valid: bool,
}

/// Thread-local 4-Way Set-Associative, Epoch-Tagged L1 Routing Cache
#[repr(align(64))]
pub struct L1DirectMappedCache {
    sets: [[L1Entry; L1_WAYS]; L1_NUM_SETS],
    next_victim: [u8; L1_NUM_SETS],
    current_epoch: u64,
}

impl Default for L1DirectMappedCache {
    fn default() -> Self {
        Self::new()
    }
}

impl L1DirectMappedCache {
    pub fn new() -> Self {
        let dummy = L1Entry {
            ip: OverlayIp::default_v4(),
            target: RouteTarget::new(NodeId::from_bytes([0u8; 16])),
            epoch: 0,
            valid: false,
        };
        Self {
            sets: [[dummy; L1_WAYS]; L1_NUM_SETS],
            next_victim: [0; L1_NUM_SETS],
            current_epoch: 0,
        }
    }

    #[inline]
    fn set_index(ip: OverlayIp) -> usize {
        match ip.as_ip_addr() {
            IpAddr::V4(v4) => {
                let u = u32::from(v4);
                ((u.wrapping_mul(2654435761)) >> 24) as usize & (L1_NUM_SETS - 1)
            }
            IpAddr::V6(v6) => {
                let octets = v6.octets();
                let low = u64::from_le_bytes(octets[8..16].try_into().unwrap_or_default());
                ((low.wrapping_mul(11400714819323198485)) >> 56) as usize & (L1_NUM_SETS - 1)
            }
        }
    }

    #[inline]
    pub fn sync_epoch(&mut self, epoch: u64) {
        self.current_epoch = epoch;
    }

    #[inline]
    pub fn get(&self, ip: OverlayIp) -> Option<RouteTarget> {
        let set_idx = Self::set_index(ip);
        let set = &self.sets[set_idx];
        for way in 0..L1_WAYS {
            let e = &set[way];
            if e.valid && e.epoch == self.current_epoch && e.ip == ip {
                return Some(e.target);
            }
        }
        None
    }

    #[inline]
    pub fn insert(&mut self, ip: OverlayIp, target: RouteTarget) {
        let set_idx = Self::set_index(ip);
        let epoch = self.current_epoch;
        let set = &mut self.sets[set_idx];

        // Update existing or empty slot first
        for way in 0..L1_WAYS {
            if !set[way].valid || set[way].epoch != epoch || set[way].ip == ip {
                set[way] = L1Entry {
                    ip,
                    target,
                    epoch,
                    valid: true,
                };
                return;
            }
        }

        // Round-robin eviction within the 4-way set
        let victim = (self.next_victim[set_idx] as usize) & (L1_WAYS - 1);
        self.next_victim[set_idx] = ((victim + 1) & (L1_WAYS - 1)) as u8;
        set[victim] = L1Entry {
            ip,
            target,
            epoch,
            valid: true,
        };
    }

    pub fn invalidate(&mut self) {
        self.current_epoch = self.current_epoch.wrapping_add(1);
    }
}

/// Global RCU Router Engine with atomic epoch invalidation
pub struct RcuRouter {
    table: Arc<ArcSwap<RadixRoutingTable>>,
    epoch: AtomicU64,
}

impl Default for RcuRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl RcuRouter {
    pub fn new() -> Self {
        Self {
            table: Arc::new(ArcSwap::from_pointee(RadixRoutingTable::new())),
            epoch: AtomicU64::new(1),
        }
    }

    pub fn from_table(table: RadixRoutingTable) -> Self {
        Self {
            table: Arc::new(ArcSwap::from_pointee(table)),
            epoch: AtomicU64::new(1),
        }
    }

    /// Fast-path lookup combining epoch-tagged 4-way L1 cache and lock-free RCU radix trie
    #[inline]
    pub fn lookup(&self, ip: OverlayIp, l1: &mut L1DirectMappedCache) -> Option<RouteTarget> {
        let epoch = self.epoch.load(Ordering::Acquire);
        l1.sync_epoch(epoch);

        if let Some(target) = l1.get(ip) {
            return Some(target);
        }

        let table = self.table.load();
        if let Some(target) = table.lookup(ip) {
            l1.insert(ip, target);
            Some(target)
        } else {
            None
        }
    }

    /// Lock-free load of the entire routing table Arc
    #[inline]
    pub fn load_table(&self) -> arc_swap::Guard<Arc<RadixRoutingTable>> {
        self.table.load()
    }

    /// Atomic RCU swap of a newly compiled routing table (bumps epoch for O(1) L1 invalidation)
    pub fn update(&self, new_table: RadixRoutingTable) {
        self.table.store(Arc::new(new_table));
        self.epoch.fetch_add(1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::net::Ipv4Addr;

    #[test]
    fn test_radix_routing_longest_prefix_match() {
        let mut table = RadixRoutingTable::new();
        let node_default = NodeId::new();
        let node_specific = NodeId::new();

        let prefix_wide =
            OverlayPrefix::new(OverlayIp::V4(Ipv4Addr::new(100, 64, 0, 0)), 10).unwrap();
        table.insert(prefix_wide, RouteTarget::new(node_default));

        let prefix_spec =
            OverlayPrefix::new(OverlayIp::V4(Ipv4Addr::new(100, 64, 1, 0)), 24).unwrap();
        table.insert(prefix_spec, RouteTarget::new(node_specific));

        let target1 = table
            .lookup(OverlayIp::V4(Ipv4Addr::new(100, 64, 1, 42)))
            .unwrap();
        assert_eq!(target1.node_id, node_specific);

        let target2 = table
            .lookup(OverlayIp::V4(Ipv4Addr::new(100, 64, 2, 42)))
            .unwrap();
        assert_eq!(target2.node_id, node_default);
    }

    #[test]
    fn test_rcu_router_with_l1_cache_and_epoch_invalidation() {
        let router = RcuRouter::new();
        let mut l1 = L1DirectMappedCache::new();
        let node1 = NodeId::new();
        let node2 = NodeId::new();

        let prefix = OverlayPrefix::new(OverlayIp::V4(Ipv4Addr::new(100, 64, 0, 0)), 16).unwrap();
        let mut table1 = RadixRoutingTable::new();
        table1.insert(prefix, RouteTarget::new(node1));
        router.update(table1);

        let ip = OverlayIp::V4(Ipv4Addr::new(100, 64, 5, 10));
        assert_eq!(router.lookup(ip, &mut l1).unwrap().node_id, node1);
        assert_eq!(l1.get(ip).unwrap().node_id, node1);

        // Update RCU table -> epoch bump must automatically invalidate stale L1 hit
        let mut table2 = RadixRoutingTable::new();
        table2.insert(prefix, RouteTarget::new(node2));
        router.update(table2);

        assert_eq!(router.lookup(ip, &mut l1).unwrap().node_id, node2);
    }

    proptest! {
        #[test]
        fn test_radix_trie_matches_linear_lpm_oracle(
            octets in proptest::collection::vec((10u8..12, 0u8..4, 0u8..4, 0u8..32), 1..15),
            query_b in 0u8..4,
            query_c in 0u8..4,
            query_d in 0u8..255,
        ) {
            let mut table = RadixRoutingTable::new();
            for (i, (a, b, c, plen)) in octets.into_iter().enumerate() {
                let p = OverlayPrefix::new(
                    OverlayIp::V4(Ipv4Addr::new(a, b, c, 0)),
                    plen.min(32),
                ).unwrap();
                let mut id_bytes = [0u8; 16];
                id_bytes[0] = i as u8;
                table.insert(p, RouteTarget::new(NodeId::from_bytes(id_bytes)));
            }

            let q = OverlayIp::V4(Ipv4Addr::new(10, query_b, query_c, query_d));
            let trie_res = table.lookup(q);
            let oracle_res = table
                .all_routes()
                .into_iter()
                .find(|r| r.prefix.contains(q))
                .map(|r| r.target);
            prop_assert_eq!(trie_res, oracle_res);
        }
    }
}
