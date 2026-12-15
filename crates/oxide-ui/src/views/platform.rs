//! Tier F-6: Native Platform Shells, System Trays & Runtime Footprint

use crate::components::*;
use crate::models::{ControlCommand, WsConnectionStatus};
use crate::state::{AppState, dispatch_command};
use dioxus::prelude::*;

#[component]
pub fn PlatformView(state: Signal<AppState>) -> Element {
    let app = state();
    let fp = &app.runtime_footprint;
    let cmd_tx = use_context::<Signal<Option<UnboundedSender<ControlCommand>>>>()();

    let rss_display = if fp.rss_bytes > 0 {
        format!("{:.1} MB", fp.rss_bytes as f64 / (1024.0 * 1024.0))
    } else {
        "--".to_string()
    };
    let bundle_display = if fp.wasm_bundle_bytes > 0 {
        format!("{} KB", fp.wasm_bundle_bytes / 1024)
    } else {
        "Native Desktop".to_string()
    };
    let uptime_display = if fp.uptime_secs > 0 {
        format!("{}s", fp.uptime_secs)
    } else {
        "--".to_string()
    };

    rsx! {
        div { class: "stack-lg",
            Card {
                title: Some("Runtime Footprint & Telemetry".to_string()),
                div { class: "grid-3",
                    div { class: "metric-box",
                        div { class: "metric-label", "Daemon Process RSS" }
                        if app.ws_status == WsConnectionStatus::Connecting && fp.rss_bytes == 0 {
                            Skeleton { width: "90px".to_string(), height: "26px".to_string() }
                        } else {
                            div { class: "metric-value", style: "color: var(--accent-emerald);", "{rss_display}" }
                        }
                        div { style: "font-size: 11px; color: var(--text-secondary); margin-top: 2px;", "Measured from /proc/self/statm" }
                    }

                    div { class: "metric-box",
                        div { class: "metric-label", "Client Delivery Target" }
                        div { class: "metric-value", style: "color: var(--accent-cyan);", "{bundle_display}" }
                        div { style: "font-size: 11px; color: var(--text-secondary); margin-top: 2px;", "Dioxus 0.7 Pure-Rust Shell" }
                    }

                    div { class: "metric-box",
                        div { class: "metric-label", "Daemon Uptime" }
                        div { class: "metric-value", style: "color: var(--accent-emerald);", "{uptime_display}" }
                        div { style: "font-size: 11px; color: var(--text-secondary); margin-top: 2px;", "Zero-poll WS delta stream" }
                    }
                }
            }

            div { class: "grid-2",
                Card {
                    title: Some("Desktop Native System Tray & Alerts".to_string()),
                    div { class: "stack-md",
                        div { class: "row-between", style: "padding: 10px 14px; background: var(--bg-elevation-1); border-radius: var(--radius-sm); border: 1px solid var(--border-subtle);",
                            div {
                                div { style: "font-weight: 600; font-size: 13px;", "Dynamic Tray Icon State" }
                                div { style: "font-size: 11px; color: var(--text-muted); margin-top: 2px;", "Reflects live daemon transport state" }
                            }
                            if fp.tray_hooked {
                                Badge { variant: BadgeVariant::Healthy, "ACTIVE" }
                            } else {
                                Badge { variant: BadgeVariant::Muted, "STANDBY" }
                            }
                        }

                        div { class: "row-between", style: "padding: 10px 14px; background: var(--bg-elevation-1); border-radius: var(--radius-sm); border: 1px solid var(--border-subtle);",
                            div {
                                div { style: "font-weight: 600; font-size: 13px;", "Native OS Desktop Notifications" }
                                div { style: "font-size: 11px; color: var(--text-muted); margin-top: 2px;", "Alerts for Oxide-Drop incoming files and failovers" }
                            }
                            Toggle {
                                checked: fp.notifications_enabled,
                                on_toggle: move |val| {
                                    state.write().runtime_footprint.notifications_enabled = val;
                                    dispatch_command(&cmd_tx, ControlCommand::SetNotificationsEnabled { enabled: val });
                                }
                            }
                        }
                    }
                }

                Card {
                    title: Some("Control Plane Build & Transport".to_string()),
                    div { class: "stack-md",
                        div { class: "metric-box",
                            div { class: "metric-label", "WebSocket Control Bus" }
                            div { style: "font-size: 13px; font-weight: 600; color: var(--accent-cyan); margin-top: 2px;", "ws://127.0.0.1:9090/api/v1/ws/control (postcard)" }
                        }

                        div { class: "metric-box",
                            div { class: "metric-label", "Daemon Build Tag" }
                            div { class: "mono-val", style: "font-size: 12px; color: var(--accent-emerald); margin-top: 2px;",
                                if fp.build_etag.is_empty() { "Awaiting daemon..." } else { "{fp.build_etag}" }
                            }
                        }
                    }
                }
            }
        }
    }
}
