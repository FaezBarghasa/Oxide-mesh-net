//! Multi-node Linux network namespace E2E & daemon bi-stream smoke verification

use oxide_daemon::config::DaemonConfig;
use oxide_daemon::engine::DaemonEngine;
use std::process::Command;

#[test]
fn test_two_node_netns_veth_connectivity() {
    if std::env::var("OXIDE_RUN_NETNS").as_deref() != Ok("1") {
        eprintln!("Skipping netns E2E (set OXIDE_RUN_NETNS=1 with CAP_NET_ADMIN to run)");
        return;
    }

    let cleanup = || {
        let _ = Command::new("ip")
            .args(["netns", "del", "oxide_ns_a"])
            .status();
        let _ = Command::new("ip")
            .args(["netns", "del", "oxide_ns_b"])
            .status();
    };
    cleanup();

    assert!(
        Command::new("ip")
            .args(["netns", "add", "oxide_ns_a"])
            .status()
            .expect("ip netns add a")
            .success()
    );
    assert!(
        Command::new("ip")
            .args(["netns", "add", "oxide_ns_b"])
            .status()
            .expect("ip netns add b")
            .success()
    );
    assert!(
        Command::new("ip")
            .args([
                "link",
                "add",
                "ox_veth_a",
                "type",
                "veth",
                "peer",
                "name",
                "ox_veth_b",
            ])
            .status()
            .expect("veth add")
            .success()
    );
    assert!(
        Command::new("ip")
            .args(["link", "set", "ox_veth_a", "netns", "oxide_ns_a"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("ip")
            .args(["link", "set", "ox_veth_b", "netns", "oxide_ns_b"])
            .status()
            .unwrap()
            .success()
    );

    for (ns, dev, ip) in [
        ("oxide_ns_a", "ox_veth_a", "10.200.1.1/24"),
        ("oxide_ns_b", "ox_veth_b", "10.200.1.2/24"),
    ] {
        assert!(
            Command::new("ip")
                .args(["netns", "exec", ns, "ip", "addr", "add", ip, "dev", dev])
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("ip")
                .args(["netns", "exec", ns, "ip", "link", "set", dev, "up"])
                .status()
                .unwrap()
                .success()
        );
    }

    let ping_ok = Command::new("ip")
        .args([
            "netns",
            "exec",
            "oxide_ns_a",
            "ping",
            "-c",
            "1",
            "-W",
            "2",
            "10.200.1.2",
        ])
        .status()
        .unwrap()
        .success();

    cleanup();
    assert!(ping_ok, "veth connectivity across namespaces failed");
}

#[tokio::test]
async fn test_daemon_engine_release_readiness_smoke() {
    use oxide_daemon::ipc::protocol::{IpcRequest, IpcResponse};
    use oxide_daemon::ipc::socket::IpcHandler;

    let engine = DaemonEngine::new(DaemonConfig::default());
    let up_resp = engine
        .handle_request(IpcRequest::Up { config_path: None })
        .await;
    assert!(matches!(up_resp, IpcResponse::Success { .. }));

    engine.magic_dns().register_peer(
        "release-node",
        std::net::Ipv4Addr::new(100, 64, 0, 77),
        None,
    );
    assert_eq!(
        engine.magic_dns().lookup_a("release-node.mesh.oxide"),
        Some(std::net::Ipv4Addr::new(100, 64, 0, 77))
    );

    let down_resp = engine.handle_request(IpcRequest::Down).await;
    assert!(matches!(down_resp, IpcResponse::Success { .. }));
}
