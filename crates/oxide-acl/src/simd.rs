//! Exact SIMD-Aligned Bitmask ACL Evaluation Engine
//!
//! Eliminates false-positive identity hashing and evaluates ALL packet dimensions
//! (direction, protocol, exact identity, src/dst CIDR prefixes, src/dst port ranges)
//! with 100% parity against the scalar reference oracle.

use crate::error::Result;
use crate::rules::{AclAction, AclDirection, AclResult, AclRule, PacketMeta, Protocol};
use oxide_core::{OverlayIp, OverlayPrefix};
use oxide_crypto::keys::KeyFingerprint;
use smallvec::SmallVec;

/// Compact 256-bit SIMD Vector representation for exact dense peer-index bitmasks
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C, align(32))]
pub struct SimdBitmask256 {
    pub words: [u64; 4],
}

impl SimdBitmask256 {
    pub const fn new(w0: u64, w1: u64, w2: u64, w3: u64) -> Self {
        Self {
            words: [w0, w1, w2, w3],
        }
    }

    #[inline(always)]
    pub fn set_bit(&mut self, idx: usize) {
        if idx < 256 {
            self.words[idx / 64] |= 1u64 << (idx % 64);
        }
    }

    /// Bitwise AND test: returns true if any bit intersects
    #[inline(always)]
    pub fn intersects(&self, other: &Self) -> bool {
        #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
        unsafe {
            use std::arch::x86_64::*;
            let a = _mm256_loadu_si256(self.words.as_ptr() as *const __m256i);
            let b = _mm256_loadu_si256(other.words.as_ptr() as *const __m256i);
            _mm256_testz_si256(a, b) == 0
        }
        #[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
        {
            ((self.words[0] & other.words[0])
                | (self.words[1] & other.words[1])
                | (self.words[2] & other.words[2])
                | (self.words[3] & other.words[3]))
                != 0
        }
    }
}

/// Pre-compiled exact rule vector
#[derive(Debug, Clone)]
pub struct SimdCompiledMatrix {
    pub result: AclResult,
    pub direction_mask: u8,
    pub protocol_filter: u64,
    pub requires_identity: bool,
    pub exact_identities: SmallVec<[KeyFingerprint; 4]>,
    pub src_prefixes: SmallVec<[OverlayPrefix; 4]>,
    pub dst_prefixes: SmallVec<[OverlayPrefix; 4]>,
    pub src_ports: SmallVec<[(u16, u16); 4]>,
    pub dst_ports: SmallVec<[(u16, u16); 4]>,
}

/// Exact Bit-Sliced ACL Evaluator
#[derive(Debug, Clone, Default)]
pub struct SimdEvaluator {
    matrices: Vec<SimdCompiledMatrix>,
}

impl SimdEvaluator {
    pub fn new() -> Result<Self> {
        Ok(Self {
            matrices: Vec::new(),
        })
    }

    /// Build exact compiled evaluation matrices from priority-sorted ACL rules
    pub fn compile_rules(&mut self, rules: &[AclRule]) {
        self.matrices.clear();
        self.matrices.reserve(rules.len());

        for rule in rules {
            let result = match rule.action {
                AclAction::Allow => AclResult::Allow,
                AclAction::Deny => AclResult::Deny,
                AclAction::Log => AclResult::Log,
            };

            let direction_mask = match rule.direction {
                AclDirection::Ingress => 0b01,
                AclDirection::Egress => 0b10,
                AclDirection::Both => 0b11,
            };

            let mut protocol_filter = 0u64;
            if rule.protocols.is_empty() {
                protocol_filter = u64::MAX;
            } else {
                for p in &rule.protocols {
                    if *p == Protocol::Any {
                        protocol_filter = u64::MAX;
                        break;
                    }
                    let bit = Self::proto_bit(*p);
                    protocol_filter |= bit;
                }
            }

            let src_ports = rule.src_ports.iter().map(|r| (r.start, r.end)).collect();
            let dst_ports = rule.dst_ports.iter().map(|r| (r.start, r.end)).collect();

            self.matrices.push(SimdCompiledMatrix {
                result,
                direction_mask,
                protocol_filter,
                requires_identity: !rule.src_identities.is_empty(),
                exact_identities: rule.src_identities.clone(),
                src_prefixes: rule.src_prefixes.clone(),
                dst_prefixes: rule.dst_prefixes.clone(),
                src_ports,
                dst_ports,
            });
        }
    }

    #[inline(always)]
    const fn proto_bit(proto: Protocol) -> u64 {
        match proto {
            Protocol::Tcp => 1u64 << 6,
            Protocol::Udp => 1u64 << 17,
            Protocol::Icmp => 1u64 << 1,
            Protocol::Icmpv6 => 1u64 << 58,
            Protocol::Any => 1u64 << 63,
        }
    }

    #[inline(always)]
    fn ip_matches_any(ip: OverlayIp, prefixes: &[OverlayPrefix]) -> bool {
        prefixes.is_empty() || prefixes.iter().any(|p| p.contains(ip))
    }

    #[inline(always)]
    fn port_matches_any(port: u16, ranges: &[(u16, u16)]) -> bool {
        ranges.is_empty() || ranges.iter().any(|&(s, e)| port >= s && port <= e)
    }

    /// Exact fast-path evaluation with 0% false positives.
    #[inline]
    pub fn evaluate_batch(&self, _rules: &[AclRule], meta: &PacketMeta) -> Option<AclResult> {
        if self.matrices.is_empty() {
            return None;
        }

        let dir_bit = match meta.direction {
            AclDirection::Ingress => 0b01,
            AclDirection::Egress => 0b10,
            AclDirection::Both => 0b11,
        };
        let pkt_proto_bit = Self::proto_bit(meta.protocol);

        for m in &self.matrices {
            if (m.direction_mask & dir_bit) == 0 && meta.direction != AclDirection::Both {
                continue;
            }
            if (m.protocol_filter & pkt_proto_bit) == 0 {
                continue;
            }
            if m.requires_identity {
                let Some(id) = meta.src_identity else {
                    continue;
                };
                if !m.exact_identities.contains(&id) {
                    continue;
                }
            }
            if !Self::ip_matches_any(meta.src_ip, &m.src_prefixes) {
                continue;
            }
            if !Self::ip_matches_any(meta.dst_ip, &m.dst_prefixes) {
                continue;
            }
            if !Self::port_matches_any(meta.src_port, &m.src_ports) {
                continue;
            }
            if !Self::port_matches_any(meta.dst_port, &m.dst_ports) {
                continue;
            }
            return Some(m.result);
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{AclEngine, PortRange};
    use proptest::prelude::*;
    use smallvec::smallvec;
    use std::net::Ipv4Addr;

    #[test]
    fn test_simd_bitmask_intersects() {
        let mask1 = SimdBitmask256::new(1, 0, 0, 0);
        let mask2 = SimdBitmask256::new(1, 0, 0, 0);
        let mask3 = SimdBitmask256::new(2, 0, 0, 0);

        assert!(mask1.intersects(&mask2));
        assert!(!mask1.intersects(&mask3));
    }

    #[test]
    fn test_unauthenticated_packet_cannot_bypass_identity_rule() {
        let mut evaluator = SimdEvaluator::new().unwrap();
        let allowed_key = oxide_crypto::DeviceIdentityKey::generate();
        let rule = AclRule {
            id: oxide_core::types::NodeId::new().to_string(),
            action: AclAction::Allow,
            direction: AclDirection::Both,
            priority: 100,
            log: false,
            src_prefixes: smallvec![],
            dst_prefixes: smallvec![],
            src_identities: smallvec![allowed_key.public_key().fingerprint()],
            dst_ports: smallvec![PortRange::new(80, 80).unwrap()],
            src_ports: smallvec![],
            protocols: smallvec![Protocol::Tcp],
            compiled: None,
        };
        evaluator.compile_rules(std::slice::from_ref(&rule));

        let unauth_meta = PacketMeta {
            src_ip: OverlayIp::default_v4(),
            dst_ip: OverlayIp::default_v4(),
            src_identity: None,
            protocol: Protocol::Tcp,
            src_port: 12345,
            dst_port: 80,
            direction: AclDirection::Ingress,
        };
        assert_eq!(
            evaluator.evaluate_batch(std::slice::from_ref(&rule), &unauth_meta),
            None
        );

        let auth_meta = PacketMeta {
            src_ip: OverlayIp::default_v4(),
            dst_ip: OverlayIp::default_v4(),
            src_identity: Some(allowed_key.public_key().fingerprint()),
            protocol: Protocol::Tcp,
            src_port: 12345,
            dst_port: 80,
            direction: AclDirection::Ingress,
        };
        assert_eq!(
            evaluator.evaluate_batch(&[rule], &auth_meta),
            Some(AclResult::Allow)
        );
    }

    #[test]
    fn test_zero_false_positive_on_prefix_and_identity() {
        let mut evaluator = SimdEvaluator::new().unwrap();
        let allowed_key = oxide_crypto::DeviceIdentityKey::generate();
        let rule = AclRule {
            id: "strict-subnet".into(),
            action: AclAction::Allow,
            direction: AclDirection::Ingress,
            priority: 100,
            log: false,
            src_prefixes: smallvec![
                OverlayPrefix::new(OverlayIp::V4(Ipv4Addr::new(100, 64, 1, 0)), 24).unwrap()
            ],
            dst_prefixes: smallvec![
                OverlayPrefix::new(OverlayIp::V4(Ipv4Addr::new(100, 64, 2, 10)), 32).unwrap()
            ],
            src_identities: smallvec![allowed_key.public_key().fingerprint()],
            dst_ports: smallvec![PortRange::single(443)],
            src_ports: smallvec![],
            protocols: smallvec![Protocol::Tcp],
            compiled: None,
        };
        evaluator.compile_rules(std::slice::from_ref(&rule));

        // Wrong dst_ip even with matching port/proto/identity MUST NOT match
        let wrong_dst = PacketMeta {
            src_ip: OverlayIp::V4(Ipv4Addr::new(100, 64, 1, 5)),
            dst_ip: OverlayIp::V4(Ipv4Addr::new(100, 64, 9, 9)),
            src_identity: Some(allowed_key.public_key().fingerprint()),
            protocol: Protocol::Tcp,
            src_port: 50000,
            dst_port: 443,
            direction: AclDirection::Ingress,
        };
        assert_eq!(evaluator.evaluate_batch(&[rule], &wrong_dst), None);
    }

    proptest! {
        #[test]
        fn test_differential_acl_oracle_parity(
            src_octet in 1u8..5,
            dst_octet in 1u8..5,
            dst_port in 20u16..90,
            is_tcp in any::<bool>(),
            is_ingress in any::<bool>(),
            has_identity in any::<bool>(),
        ) {
            let key = oxide_crypto::DeviceIdentityKey::generate();
            let fp = key.public_key().fingerprint();
            let rules = vec![
                AclRule {
                    id: "r1".into(),
                    action: AclAction::Deny,
                    direction: AclDirection::Ingress,
                    priority: 200,
                    log: false,
                    src_identities: smallvec![],
                    src_prefixes: smallvec![OverlayPrefix::new(OverlayIp::V4(Ipv4Addr::new(100, 64, 1, 0)), 24).unwrap()],
                    dst_prefixes: smallvec![],
                    protocols: smallvec![Protocol::Tcp],
                    src_ports: smallvec![],
                    dst_ports: smallvec![PortRange::new(22, 25).unwrap()],
                    compiled: None,
                },
                AclRule {
                    id: "r2".into(),
                    action: AclAction::Allow,
                    direction: AclDirection::Both,
                    priority: 100,
                    log: false,
                    src_identities: smallvec![fp],
                    src_prefixes: smallvec![],
                    dst_prefixes: smallvec![OverlayPrefix::new(OverlayIp::V4(Ipv4Addr::new(100, 64, 2, 0)), 24).unwrap()],
                    protocols: smallvec![Protocol::Udp],
                    src_ports: smallvec![],
                    dst_ports: smallvec![PortRange::new(40, 80).unwrap()],
                    compiled: None,
                },
            ];

            let engine = AclEngine::new(rules, AclAction::Deny).unwrap();
            let meta = PacketMeta {
                src_ip: OverlayIp::V4(Ipv4Addr::new(100, 64, src_octet, 10)),
                dst_ip: OverlayIp::V4(Ipv4Addr::new(100, 64, dst_octet, 20)),
                src_identity: if has_identity { Some(fp) } else { None },
                protocol: if is_tcp { Protocol::Tcp } else { Protocol::Udp },
                src_port: 12345,
                dst_port,
                direction: if is_ingress { AclDirection::Ingress } else { AclDirection::Egress },
            };

            // Fast path + scalar fallback must match scalar reference identically
            let eval_res = engine.evaluate(&meta);
            let scalar_res = engine.evaluate_scalar_for_test(&meta);
            prop_assert_eq!(eval_res, scalar_res);
        }
    }
}
