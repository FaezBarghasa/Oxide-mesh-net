//! Main Dioxus application shell and route coordinator for oxide-ui

use crate::components::icons::*;
use crate::components::*;
use crate::models::{ControlCommand, NodeState, WsConnectionStatus};
use crate::state::{
    ActiveView, AppState, IpcBridgeConfig, create_command_channel, dispatch_command,
};
use crate::theme::EMBEDDED_CSS;
use crate::views::*;
use dioxus::prelude::*;
use futures_util::channel::mpsc::UnboundedSender;

#[component]
pub fn App() -> Element {
    let mut state = use_signal(AppState::default);

    let cmd_tx_hook: Signal<Option<UnboundedSender<ControlCommand>>> = use_signal(|| None);
    let mut cmd_tx_sig = cmd_tx_hook;
    use_context_provider(|| cmd_tx_hook);

    use_hook(move || {
        let (tx, _rx) = create_command_channel();
        cmd_tx_sig.set(Some(tx));
        #[cfg(all(
            not(target_arch = "wasm32"),
            not(feature = "demo-mock"),
            any(feature = "desktop", feature = "server")
        ))]
        {
            spawn(async move {
                crate::state::ipc::run_ws_bridge(state, _rx, IpcBridgeConfig::default()).await;
            });
        }
    });

    let app = state();
    let cmd_tx = cmd_tx_hook();

    rsx! {
        // Embedded zero-bloat hardware accelerated design token CSS
        style { "{EMBEDDED_CSS}" }

        div {
            class: "app-shell",
            tabindex: "-1",
            onkeydown: move |evt| {
                let mods = evt.modifiers();
                let is_k = matches!(evt.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("k"));
                if is_k && (mods.meta() || mods.ctrl()) {
                    evt.prevent_default();
                    let next = !state().cmd_palette_open;
                    state.write().cmd_palette_open = next;
                } else if evt.key() == Key::Escape {
                    let mut s = state.write();
                    if s.cmd_palette_open {
                        s.cmd_palette_open = false;
                    } else if s.is_drawer_open {
                        s.is_drawer_open = false;
                    }
                }
            },
            // App Header
            header { class: "app-header",
                div { class: "brand-section",
                    div { class: "brand-badge",
                        IconShield { size: 16, color: "#070709" }
                    }
                    span { "OXIDE MESH NET" }
                    Badge { variant: BadgeVariant::Cyan, "v0.1.0-pure-rust" }
                }

                div { class: "header-telemetry",
                    button {
                        r#type: "button",
                        class: "btn btn-ghost",
                        style: "padding: 5px 10px; font-size: 12px;",
                        aria_label: "Open command palette",
                        onclick: move |_| state.write().cmd_palette_open = true,
                        span { "Search / Commands" }
                        span { class: "cmd-kbd", "Ctrl+K" }
                    }

                    div { class: "row-gap-sm",
                        div {
                            style: if app.node_state == NodeState::Connected {
                                "width: 8px; height: 8px; border-radius: 50%; background: var(--accent-emerald);"
                            } else if app.ws_status == WsConnectionStatus::Connecting || app.ws_status == WsConnectionStatus::Reconnecting {
                                "width: 8px; height: 8px; border-radius: 50%; background: var(--accent-amber);"
                            } else {
                                "width: 8px; height: 8px; border-radius: 50%; background: var(--accent-rose);"
                            }
                        }
                        span { style: "font-size: 12px; font-weight: 600; color: var(--text-secondary);",
                            match app.ws_status {
                                WsConnectionStatus::Connected => "DAEMON SYNCED",
                                WsConnectionStatus::Connecting => "CONNECTING",
                                WsConnectionStatus::Reconnecting => "RECONNECTING",
                                WsConnectionStatus::Disconnected => "OFFLINE",
                            }
                        }
                    }

                    span { class: "mono-val", style: "font-size: 12px; color: var(--accent-cyan);",
                        "{app.telemetry.overlay_ipv4}"
                    }
                }
            }

            // Desktop Sidebar Navigation
            aside { class: "app-sidebar", aria_label: "Primary Navigation",
                nav { class: "nav-group",
                    div { class: "nav-label", "Mesh Network" }

                    button {
                        r#type: "button",
                        class: if app.current_view == ActiveView::Dashboard { "nav-item active" } else { "nav-item" },
                        aria_current: if app.current_view == ActiveView::Dashboard { "page" } else { "false" },
                        onclick: move |_| state.write().current_view = ActiveView::Dashboard,
                        IconActivity { size: 16 }
                        "Dashboard"
                    }

                    button {
                        r#type: "button",
                        class: if app.current_view == ActiveView::Routing { "nav-item active" } else { "nav-item" },
                        aria_current: if app.current_view == ActiveView::Routing { "page" } else { "false" },
                        onclick: move |_| state.write().current_view = ActiveView::Routing,
                        IconGlobe { size: 16 }
                        "Routing & Egress"
                    }

                    button {
                        r#type: "button",
                        class: if app.current_view == ActiveView::Obfuscation { "nav-item active" } else { "nav-item" },
                        aria_current: if app.current_view == ActiveView::Obfuscation { "page" } else { "false" },
                        onclick: move |_| state.write().current_view = ActiveView::Obfuscation,
                        IconLock { size: 16 }
                        "Stealth & Anti-DPI"
                    }

                    div { class: "nav-label", style: "margin-top: 12px;", "Security & Identity" }

                    button {
                        r#type: "button",
                        class: if app.current_view == ActiveView::Identity { "nav-item active" } else { "nav-item" },
                        aria_current: if app.current_view == ActiveView::Identity { "page" } else { "false" },
                        onclick: move |_| state.write().current_view = ActiveView::Identity,
                        IconShield { size: 16 }
                        "Zero-Trust & ACL"
                    }

                    button {
                        r#type: "button",
                        class: if app.current_view == ActiveView::Services { "nav-item active" } else { "nav-item" },
                        aria_current: if app.current_view == ActiveView::Services { "page" } else { "false" },
                        onclick: move |_| state.write().current_view = ActiveView::Services,
                        IconServer { size: 16 }
                        "Network Services"
                    }

                    button {
                        r#type: "button",
                        class: if app.current_view == ActiveView::Audit { "nav-item active" } else { "nav-item" },
                        aria_current: if app.current_view == ActiveView::Audit { "page" } else { "false" },
                        onclick: move |_| state.write().current_view = ActiveView::Audit,
                        IconDatabase { size: 16 }
                        "Merkle Ledger & Debug"
                    }

                    button {
                        r#type: "button",
                        class: if app.current_view == ActiveView::Platform { "nav-item active" } else { "nav-item" },
                        aria_current: if app.current_view == ActiveView::Platform { "page" } else { "false" },
                        onclick: move |_| state.write().current_view = ActiveView::Platform,
                        IconCpu { size: 16 }
                        "Platform & Adapters"
                    }
                }

                div { style: "padding: 12px; background: var(--bg-elevation-1); border-radius: var(--radius-sm); border: 1px solid var(--border-subtle); font-size: 11px; color: var(--text-muted);",
                    div { "Pure-Rust Dioxus Client" }
                    div { style: "font-family: var(--font-mono); color: var(--accent-cyan); margin-top: 2px;", "Actix Web IPC Direct" }
                }
            }

            // Main Content Body
            main { class: "app-content",
                if app.ws_status != WsConnectionStatus::Connected {
                    div {
                        class: if app.ws_status == WsConnectionStatus::Disconnected {
                            "conn-banner conn-banner--error"
                        } else {
                            "conn-banner conn-banner--warn"
                        },
                        role: "status",
                        div { class: "row-gap-sm",
                            IconAlert { size: 15, color: "var(--accent-amber)" }
                            span {
                                if app.ws_status == WsConnectionStatus::Reconnecting {
                                    "Daemon WebSocket reconnecting (attempt {app.reconnect_attempts})..."
                                } else if app.ws_status == WsConnectionStatus::Connecting {
                                    "Awaiting oxide-daemon telemetry handshake on ws://127.0.0.1:9090/api/v1/ws/control..."
                                } else {
                                    "Disconnected from oxide-daemon control plane."
                                }
                            }
                        }
                        Button {
                            variant: ButtonVariant::Ghost,
                            on_click: {
                                let tx = cmd_tx.clone();
                                move |_| {
                                    dispatch_command(&tx, ControlCommand::RequestSnapshot);
                                }
                            },
                            IconRefresh { size: 14 }
                            "Retry Sync"
                        }
                    }
                }

                match app.current_view {
                    ActiveView::Dashboard => rsx! { DashboardView { state } },
                    ActiveView::Routing => rsx! { RoutingView { state } },
                    ActiveView::Obfuscation => rsx! { ObfuscationView { state } },
                    ActiveView::Identity => rsx! { IdentityView { state } },
                    ActiveView::Services => rsx! { ServicesView { state } },
                    ActiveView::Audit => rsx! { AuditView { state } },
                    ActiveView::Platform => rsx! { PlatformView { state } },
                }
            }

            CommandPalette { state, cmd_tx: cmd_tx.clone() }
            ToastContainer { toasts: app.toasts.clone() }

            // Mobile Bottom Navigation Bar (all 7 views reachable)
            nav { class: "mobile-nav", aria_label: "Mobile Navigation",
                button {
                    r#type: "button",
                    class: if app.current_view == ActiveView::Dashboard { "mobile-nav-item active" } else { "mobile-nav-item" },
                    aria_current: if app.current_view == ActiveView::Dashboard { "page" } else { "false" },
                    onclick: move |_| state.write().current_view = ActiveView::Dashboard,
                    IconActivity { size: 18 }
                    span { "Status" }
                }
                button {
                    r#type: "button",
                    class: if app.current_view == ActiveView::Routing { "mobile-nav-item active" } else { "mobile-nav-item" },
                    aria_current: if app.current_view == ActiveView::Routing { "page" } else { "false" },
                    onclick: move |_| state.write().current_view = ActiveView::Routing,
                    IconGlobe { size: 18 }
                    span { "Routing" }
                }
                button {
                    r#type: "button",
                    class: if app.current_view == ActiveView::Obfuscation { "mobile-nav-item active" } else { "mobile-nav-item" },
                    aria_current: if app.current_view == ActiveView::Obfuscation { "page" } else { "false" },
                    onclick: move |_| state.write().current_view = ActiveView::Obfuscation,
                    IconLock { size: 18 }
                    span { "Stealth" }
                }
                button {
                    r#type: "button",
                    class: if app.current_view == ActiveView::Identity { "mobile-nav-item active" } else { "mobile-nav-item" },
                    aria_current: if app.current_view == ActiveView::Identity { "page" } else { "false" },
                    onclick: move |_| state.write().current_view = ActiveView::Identity,
                    IconShield { size: 18 }
                    span { "Access" }
                }
                button {
                    r#type: "button",
                    class: if app.current_view == ActiveView::Services { "mobile-nav-item active" } else { "mobile-nav-item" },
                    aria_current: if app.current_view == ActiveView::Services { "page" } else { "false" },
                    onclick: move |_| state.write().current_view = ActiveView::Services,
                    IconServer { size: 18 }
                    span { "Services" }
                }
                button {
                    r#type: "button",
                    class: if app.current_view == ActiveView::Audit { "mobile-nav-item active" } else { "mobile-nav-item" },
                    aria_current: if app.current_view == ActiveView::Audit { "page" } else { "false" },
                    onclick: move |_| state.write().current_view = ActiveView::Audit,
                    IconDatabase { size: 18 }
                    span { "Audit" }
                }
                button {
                    r#type: "button",
                    class: if app.current_view == ActiveView::Platform { "mobile-nav-item active" } else { "mobile-nav-item" },
                    aria_current: if app.current_view == ActiveView::Platform { "page" } else { "false" },
                    onclick: move |_| state.write().current_view = ActiveView::Platform,
                    IconCpu { size: 18 }
                    span { "Platform" }
                }
            }
        }
    }
}
