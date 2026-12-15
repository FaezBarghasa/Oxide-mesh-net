//! Tier 3 Zero-Allocation Hot-Path Proof Test
//!
//! Enforces with a custom `#[global_allocator]` that `DaemonEngine::process_tun_packet_fast`
//! performs **0 heap allocations** in steady-state packet forwarding.

use oxide_core::{NodeId, OverlayIp, OverlayPrefix};
use oxide_daemon::config::StaticRouteConfig;
use oxide_daemon::{DaemonConfig, DaemonEngine};
use oxide_transport::routing::L1DirectMappedCache;
use std::alloc::{GlobalAlloc, Layout, System};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingAllocator;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static COUNTING_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING_ENABLED.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn test_hot_path_zero_heap_allocations_and_static_routes() {
    let target_node = NodeId::new();
    let cfg = DaemonConfig {
        static_routes: vec![StaticRouteConfig {
            prefix: OverlayPrefix::new(OverlayIp::V4(Ipv4Addr::new(100, 64, 9, 0)), 24)
                .unwrap()
                .to_string(),
            target_node: target_node.to_string(),
            pmtu: Some(1380),
        }],
        ..Default::default()
    };

    let daemon = DaemonEngine::new(cfg);
    let mut l1 = L1DirectMappedCache::new();

    let mut pkt = vec![
        0x45, 0x00, 0x00, 0x28, 0x00, 0x01, 0x00, 0x00, 0x40, 0x06, 0x00, 0x00, 100, 64, 0, 1, 100,
        64, 9, 42, // Dst IP: 100.64.9.42
        0x00, 0x50, 0x01, 0xBB, 0x00, 0x00, 0x00, 0x00, 0x50, 0x02, 0x72, 0x10, 0x00, 0x00, 0x00,
        0x00,
    ];

    // Warm L1 cache once
    let r1 = daemon.process_tun_packet_fast(&mut pkt, &mut l1).unwrap();
    assert_eq!(r1.node_id, target_node);
    assert_eq!(r1.pmtu, 1380);

    // Measure allocations on 1,000 steady-state hot-path packet evaluations
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    COUNTING_ENABLED.store(true, Ordering::SeqCst);
    for _ in 0..1000 {
        let r = daemon.process_tun_packet_fast(&mut pkt, &mut l1);
        assert!(r.is_some());
    }
    COUNTING_ENABLED.store(false, Ordering::SeqCst);

    assert_eq!(
        ALLOC_COUNT.load(Ordering::SeqCst),
        0,
        "Hot-path packet processing must perform ZERO heap allocations"
    );
}
