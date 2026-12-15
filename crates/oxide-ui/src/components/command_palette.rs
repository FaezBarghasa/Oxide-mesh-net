//! Global Cmd+K / Ctrl+K Command Palette with keyboard navigation

use crate::components::icons::{IconActivity, IconChevronRight, IconGlobe, IconLock, IconShield};
use crate::models::ControlCommand;
use crate::state::{ActiveView, AppState, dispatch_command};
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
struct PaletteEntry {
    id: &'static str,
    label: String,
    shortcut: &'static str,
    category: &'static str,
    action: PaletteAction,
}

#[derive(Clone, PartialEq)]
enum PaletteAction {
    Navigate(ActiveView),
    ToggleWss,
    ClearExitNode,
    InspectPeer(String),
}

fn execute_palette_action(
    mut state: Signal<AppState>,
    cmd_tx: &Option<UnboundedSender<ControlCommand>>,
    action: &PaletteAction,
) {
    let mut s = state.write();
    s.cmd_palette_open = false;
    match action {
        PaletteAction::Navigate(v) => s.current_view = *v,
        PaletteAction::ToggleWss => {
            let next = !s.port_hop_state.emergency_wss_fallback_active;
            s.port_hop_state.emergency_wss_fallback_active = next;
            let sni = s.reality_config.sni_target.clone();
            let reality = s.reality_config.enabled;
            let pad = s.dpi_config.padding_max_bytes;
            dispatch_command(
                cmd_tx,
                ControlCommand::SetObfuscation {
                    emergency_wss: next,
                    reality_enabled: reality,
                    sni_target: sni,
                    padding_max_bytes: pad,
                },
            );
        }
        PaletteAction::ClearExitNode => {
            for e in &mut s.exit_nodes {
                e.is_active = false;
            }
            dispatch_command(
                cmd_tx,
                ControlCommand::SetExitNode {
                    node_id: None,
                    allow_lan: true,
                },
            );
        }
        PaletteAction::InspectPeer(peer_id) => {
            if let Some(peer) = s.active_peers.iter().find(|p| &p.id == peer_id).cloned() {
                s.current_view = ActiveView::Dashboard;
                s.is_drawer_open = true;
                s.selected_peer_diagnostics = Some(crate::models::PeerDeepDiagnostics {
                    peer_id: peer.id.clone(),
                    quic_version: "RFC 9000 (v1)".to_string(),
                    congestion_algorithm: "BBRv2".to_string(),
                    bbr_pacing_rate_mbps: 0.0,
                    bbr_inflight_bytes: 0,
                    rss_socket_pool_index: 0,
                    public_key_ed25519: "ed25519:live-session".to_string(),
                    rekey_interval_secs: 180,
                    tpm_endorsement_verified: true,
                    last_ping_rtt_us: Some((peer.rtt_ms * 1000.0) as u32),
                });
            }
        }
    }
}

#[component]
pub fn CommandPalette(mut state: Signal<AppState>) -> Element {
    let app = state();
    if !app.cmd_palette_open {
        return rsx! {};
    }
    let cmd_tx = use_context::<Signal<Option<UnboundedSender<ControlCommand>>>>()();

    let mut query = use_signal(String::new);
    let mut active_idx = use_signal(|| 0usize);

    let mut entries = vec![
        PaletteEntry {
            id: "nav-dash",
            label: "Go to Mesh Overview".into(),
            shortcut: "G D",
            category: "View",
            action: PaletteAction::Navigate(ActiveView::Dashboard),
        },
        PaletteEntry {
            id: "nav-route",
            label: "Go to Routing & Exit Nodes".into(),
            shortcut: "G R",
            category: "View",
            action: PaletteAction::Navigate(ActiveView::Routing),
        },
        PaletteEntry {
            id: "nav-obf",
            label: "Go to Anti-Censorship & DPI".into(),
            shortcut: "G O",
            category: "View",
            action: PaletteAction::Navigate(ActiveView::Obfuscation),
        },
        PaletteEntry {
            id: "nav-id",
            label: "Go to Zero-Trust Identity & ACL Matrix".into(),
            shortcut: "G I",
            category: "View",
            action: PaletteAction::Navigate(ActiveView::Identity),
        },
        PaletteEntry {
            id: "nav-srv",
            label: "Go to MagicDNS, Oxide-Drop & Funnel".into(),
            shortcut: "G S",
            category: "View",
            action: PaletteAction::Navigate(ActiveView::Services),
        },
        PaletteEntry {
            id: "nav-audit",
            label: "Go to Cryptographic Audit & Packet Stream".into(),
            shortcut: "G A",
            category: "View",
            action: PaletteAction::Navigate(ActiveView::Audit),
        },
        PaletteEntry {
            id: "nav-plat",
            label: "Go to Runtime Footprint & Shell".into(),
            shortcut: "G P",
            category: "View",
            action: PaletteAction::Navigate(ActiveView::Platform),
        },
        PaletteEntry {
            id: "act-wss",
            label: if app.port_hop_state.emergency_wss_fallback_active {
                "Disable Emergency WSS Fallback".into()
            } else {
                "Enable Emergency WSS Fallback".into()
            },
            shortcut: "WSS",
            category: "Transport",
            action: PaletteAction::ToggleWss,
        },
        PaletteEntry {
            id: "act-exit-clear",
            label: "Clear Active Exit Node".into(),
            shortcut: "EXT",
            category: "Routing",
            action: PaletteAction::ClearExitNode,
        },
    ];

    for peer in &app.active_peers {
        entries.push(PaletteEntry {
            id: "peer",
            label: format!("Inspect peer {} ({})", peer.hostname, peer.overlay_ip),
            shortcut: "PEER",
            category: "Peer",
            action: PaletteAction::InspectPeer(peer.id.clone()),
        });
    }

    let q = query().to_lowercase();
    let filtered: Vec<PaletteEntry> = entries
        .into_iter()
        .filter(|e| {
            q.is_empty()
                || e.label.to_lowercase().contains(&q)
                || e.category.to_lowercase().contains(&q)
        })
        .collect();

    let count = filtered.len();
    let current_idx = if count == 0 {
        0
    } else {
        active_idx().min(count - 1)
    };

    rsx! {
        div {
            class: "cmd-backdrop",
            role: "dialog",
            aria_modal: "true",
            aria_label: "Command Palette",
            onclick: move |_| {
                state.write().cmd_palette_open = false;
            },
            div {
                class: "cmd-palette",
                onclick: move |evt| evt.stop_propagation(),
                onkeydown: move |evt| {
                    match evt.key() {
                        Key::Escape => state.write().cmd_palette_open = false,
                        Key::ArrowDown if count > 0 => {
                            active_idx.set((current_idx + 1) % count);
                        }
                        Key::ArrowUp if count > 0 => {
                            active_idx.set(if current_idx == 0 { count - 1 } else { current_idx - 1 });
                        }
                        Key::Enter => {
                            if let Some(item) = filtered.get(current_idx) {
                                execute_palette_action(state, &cmd_tx, &item.action);
                            }
                        }
                        _ => {}
                    }
                },
                div { class: "cmd-input-row",
                    IconShield { size: 16, color: "var(--accent-cyan)" }
                    input {
                        class: "cmd-input",
                        autofocus: true,
                        placeholder: "Type a command, view, or peer hostname...",
                        value: "{query}",
                        oninput: move |evt| {
                            query.set(evt.value());
                            active_idx.set(0);
                        },
                    }
                    span { class: "cmd-kbd", "ESC" }
                }

                div { class: "cmd-list", role: "listbox",
                    if filtered.is_empty() {
                        div { class: "empty-state", style: "border: none; background: transparent; padding: 24px;",
                            div { class: "empty-state-title", "No matching commands" }
                            div { class: "empty-state-desc", "Try 'routing', 'acl', 'wss', or a peer hostname." }
                        }
                    } else {
                        for (idx, item) in filtered.iter().enumerate() {
                            button {
                                r#type: "button",
                                key: "{item.id}-{idx}",
                                role: "option",
                                aria_selected: if idx == current_idx { "true" } else { "false" },
                                class: if idx == current_idx { "cmd-item cmd-item--active" } else { "cmd-item" },
                                onclick: {
                                    let action = item.action.clone();
                                    let tx = cmd_tx.clone();
                                    move |_| execute_palette_action(state, &tx, &action)
                                },
                                div { class: "row-gap-sm",
                                    match item.category {
                                        "Transport" => rsx! { IconActivity { size: 14, color: "var(--accent-violet)" } },
                                        "Routing" => rsx! { IconGlobe { size: 14, color: "var(--accent-emerald)" } },
                                        "Peer" => rsx! { IconLock { size: 14, color: "var(--accent-cyan)" } },
                                        _ => rsx! { IconChevronRight { size: 14, color: "var(--text-muted)" } },
                                    }
                                    span { "{item.label}" }
                                }
                                span { class: "cmd-kbd", "{item.shortcut}" }
                            }
                        }
                    }
                }
            }
        }
    }
}
