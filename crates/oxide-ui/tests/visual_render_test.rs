//! Headless rendering, perceptual token, and wire-protocol verification for oxide-ui

use dioxus::prelude::*;
use oxide_ui::app::App;
use oxide_ui::models::{ControlCommand, NodeState, WsConnectionStatus, WsServerFrame};
use oxide_ui::state::{ActiveView, AppState, StateReconciler};

#[test]
fn test_app_state_honest_disconnected_and_demo_mock() {
    let disconnected = AppState::default();
    assert_eq!(disconnected.current_view, ActiveView::Dashboard);
    assert_eq!(disconnected.node_state, NodeState::Connecting);
    assert_eq!(disconnected.ws_status, WsConnectionStatus::Connecting);
    assert_eq!(disconnected.active_peers.len(), 0);
    assert_eq!(disconnected.telemetry.overlay_ipv4, "--");

    let demo = AppState::demo_mock();
    assert_eq!(demo.node_state, NodeState::Connected);
    assert_eq!(demo.active_peers.len(), 3);
    assert_eq!(demo.exit_nodes.len() + demo.advertised_subnets.len(), 3);
    assert_eq!(demo.telemetry.overlay_ipv4, "100.64.0.42");
}

#[test]
fn test_all_views_navigation_transitions() {
    let mut state = AppState::default();
    let views = [
        ActiveView::Dashboard,
        ActiveView::Routing,
        ActiveView::Obfuscation,
        ActiveView::Identity,
        ActiveView::Services,
        ActiveView::Audit,
        ActiveView::Platform,
    ];

    for view in views {
        state.current_view = view;
        assert_eq!(state.current_view, view);
    }
}

#[test]
fn test_embedded_css_oklch_and_motion_tokens() {
    let css = oxide_ui::EMBEDDED_CSS;
    assert!(css.contains("--bg-canvas: oklch("));
    assert!(css.contains("--accent-cyan: oklch("));
    assert!(css.contains("--accent-emerald: oklch("));
    assert!(css.contains("color-mix(in oklch,"));
    assert!(css.contains("--ease-spring:"));
    assert!(css.contains(".app-shell"));
    assert!(css.contains(".app-sidebar"));
    assert!(css.contains(".mobile-nav"));
    assert!(css.contains(".cmd-palette"));
    assert!(css.contains(".topology-canvas"));
    assert!(css.contains(".skeleton"));
    assert!(css.contains(".empty-state"));
    assert!(css.contains(".conn-banner"));
    assert!(css.contains("@media (max-width: 860px)"));
    assert!(css.contains(":focus-visible"));
    assert!(css.contains("prefers-reduced-motion"));
}

#[test]
fn test_headless_app_dom_render() {
    let mut dom = VirtualDom::new(App);
    dom.rebuild_in_place();

    let rendered = dioxus_ssr::render(&dom);
    assert!(rendered.contains("OXIDE MESH NET"));
    assert!(rendered.contains("CONNECTING"));
    assert!(rendered.contains("conn-banner"));
    assert!(rendered.contains("skeleton"));
    assert!(rendered.contains("Ctrl+K"));
    assert!(rendered.contains("Dashboard"));
    assert!(rendered.contains("Routing"));
    assert!(rendered.contains("Stealth"));
    assert!(rendered.contains("mobile-nav"));
    assert!(rendered.contains("aria-current=\"page\""));
    assert!(rendered.contains("<button"));
    assert!(rendered.contains("Audit"));
    assert!(rendered.contains("Platform"));
}

#[test]
fn test_postcard_command_and_delta_roundtrip() {
    let cmd = ControlCommand::UpdateAclRule {
        src_tag: "tag:dev".into(),
        dst_tag: "tag:prod".into(),
        is_allowed: true,
    };
    let bytes = StateReconciler::encode_command_postcard(&cmd).expect("encode cmd");
    let decoded: ControlCommand = postcard::from_bytes(&bytes).expect("decode cmd");
    assert_eq!(decoded, cmd);

    let demo = AppState::demo_mock();
    let frame = WsServerFrame::Delta(Box::new(oxide_ui::models::DaemonStateDelta {
        timestamp_ms: 123456,
        node_state: NodeState::Connected,
        telemetry: demo.telemetry,
        active_peer_count: 3,
        active_exit_node: None,
        emergency_transport_active: false,
        peers: Some(demo.active_peers),
        acl_cells: Some(demo.acl_cells),
        merkle_logs: None,
        packet_stream: None,
        footprint: None,
    }));
    let frame_bytes = postcard::to_allocvec(&frame).expect("encode frame");
    let decoded_frame = StateReconciler::decode_frame_postcard(&frame_bytes).expect("decode frame");
    assert_eq!(decoded_frame, frame);
}
