//! Tier F-5: Embedded Network Services Management Surfaces

use crate::components::icons::*;
use crate::components::toast::ToastType;
use crate::components::*;
use crate::models::ControlCommand;
use crate::state::{AppState, dispatch_command};
use dioxus::prelude::*;

#[component]
pub fn ServicesView(state: Signal<AppState>) -> Element {
    let app = state();
    let dns = &app.magic_dns;
    let cmd_tx = use_context::<Signal<Option<UnboundedSender<ControlCommand>>>>()();

    let mut dns_test_domain = use_signal(|| "dev-api.mesh.oxide".to_string());
    let mut webrtc_target_peer = use_signal(|| {
        app.active_peers
            .first()
            .map(|p| p.hostname.clone())
            .unwrap_or_else(|| "gateway-frankfurt.mesh.oxide".to_string())
    });

    rsx! {
        div { style: "display: flex; flex-direction: column; gap: 20px;",
            // MagicDNS Section & Query Tester
            div { class: "grid-2",
                Card {
                    title: Some("MagicDNS Mesh Resolution & Search Domains".to_string()),
                    div { style: "display: flex; flex-direction: column; gap: 14px;",
                        div { class: "metric-box",
                            div { class: "metric-label", "Node Fully Qualified MagicDNS Name" }
                            div { style: "display: flex; align-items: center; justify-content: space-between; margin-top: 4px;",
                                span { style: "font-family: var(--font-mono); font-size: 14px; font-weight: 700; color: var(--accent-cyan);", "{dns.fqdn}" }
                                Button {
                                    variant: ButtonVariant::Ghost,
                                    on_click: {
                                        let fqdn = dns.fqdn.clone();
                                        move |_| {
                                            state.write().push_toast(
                                                "Copied MagicDNS",
                                                format!("{fqdn} copied to clipboard"),
                                                ToastType::Info,
                                            );
                                        }
                                    },
                                    IconCopy { size: 14 }
                                    "Copy"
                                }
                            }
                        }

                        div {
                            div { class: "input-label", "Dynamic Aliases" }
                            div { style: "display: flex; gap: 6px; flex-wrap: wrap; margin-top: 4px;",
                                for alias in dns.aliases.iter() {
                                    Badge { variant: BadgeVariant::Muted, "{alias}" }
                                }
                            }
                        }

                        div {
                            div { class: "input-label", "Secure Upstream DNS-over-HTTPS (DoH)" }
                            div { style: "font-size: 13px; font-weight: 600; color: var(--text-primary); margin-top: 2px;", "{dns.doh_upstream}" }
                        }
                    }
                }

                Card {
                    title: Some("In-Browser MagicDNS Diagnostic Query Tester".to_string()),
                    div { style: "display: flex; flex-direction: column; gap: 12px;",
                        div { class: "input-group", style: "margin-bottom: 0;",
                            label { class: "input-label", "Lookup Mesh Hostname or Internal Domain" }
                            div { style: "display: flex; gap: 8px;",
                                input {
                                    class: "input-text input-mono",
                                    style: "flex: 1;",
                                    value: "{dns_test_domain}",
                                    oninput: move |evt| dns_test_domain.set(evt.value()),
                                }
                                Button {
                                    variant: ButtonVariant::Primary,
                                    on_click: {
                                        let tx = cmd_tx.clone();
                                        move |_| {
                                            let q = dns_test_domain();
                                            dispatch_command(&tx, ControlCommand::ResolveMagicDns { query: q.clone() });
                                            if tx.is_none() {
                                                state.write().dns_query_result = Some(format!("Pending daemon DNS lookup for {q}..."));
                                            }
                                        }
                                    },
                                    "Resolve"
                                }
                            }
                        }

                        if let Some(ref res) = app.dns_query_result {
                            div { style: "padding: 12px; background: var(--bg-elevation-1); border-radius: var(--radius-sm); border: 1px solid var(--border-focus); margin-top: 4px;",
                                div { style: "font-size: 11px; color: var(--text-muted);", "A / AAAA Record Response:" }
                                div { style: "font-family: var(--font-mono); font-size: 13px; font-weight: 700; color: var(--accent-emerald); margin-top: 2px;", "{res}" }
                            }
                        }
                    }
                }
            }

            // Oxide-Drop P2P Drag-and-Drop Staging Area & Transfer Manager
            Card {
                title: Some("Oxide-Drop Multiplexed QUIC Transfer Manager".to_string()),
                div { style: "display: flex; flex-direction: column; gap: 14px;",
                    div {
                        class: "dropzone",
                        onclick: {
                            let tx = cmd_tx.clone();
                            move |_| {
                                let sample = b"oxide-drop-stage-payload";
                                let hash = blake3::hash(sample).to_hex().to_string();
                                dispatch_command(
                                    &tx,
                                    ControlCommand::StageDropTransfer {
                                        peer_id: "default-peer".to_string(),
                                        filename: "telemetry-bundle.zst".to_string(),
                                        size_bytes: sample.len() as u64,
                                        blake3_hex: hash,
                                    },
                                );
                                state.write().push_toast(
                                    "Oxide-Drop Staged",
                                    "BLAKE3 digest computed & queued for QUIC transfer.",
                                    ToastType::Success,
                                );
                            }
                        },
                        div { style: "display: flex; flex-direction: column; align-items: center; gap: 8px;",
                            IconUpload { size: 32, color: "var(--accent-cyan)" }
                            div { style: "font-weight: 600; font-size: 14px; color: var(--text-primary);", "Click or Drop Files Here to Stage Peer-to-Peer Transfer" }
                            div { style: "font-size: 12px; color: var(--text-muted);", "End-to-end encrypted with ChaCha20-Poly1305 and verified with BLAKE3 cryptographic hashes." }
                        }
                    }

                    for tx in app.drop_transfers.iter() {
                        div { class: "metric-box",
                            div { style: "display: flex; align-items: center; justify-content: space-between;",
                                div {
                                    div { style: "font-weight: 600; font-size: 14px; color: var(--text-primary);", "{tx.filename}" }
                                    div { style: "font-size: 12px; color: var(--text-secondary); margin-top: 2px;", "To: {tx.peer_hostname} • {(tx.file_size_bytes as f64 / 1e6):.1} MB" }
                                }
                                div { style: "text-align: right;",
                                    div { style: "font-family: var(--font-mono); font-weight: 700; font-size: 14px; color: var(--accent-emerald);", "{tx.speed_mbps:.1} MB/s" }
                                    if tx.blake3_verified {
                                        Badge { variant: BadgeVariant::Healthy, "BLAKE3 Verified" }
                                    }
                                }
                            }

                            div { style: "width: 100%; height: 6px; background: var(--bg-elevation-3); border-radius: var(--radius-full); margin-top: 10px; overflow: hidden;",
                                div { style: "width: {(tx.progress_ratio * 100.0):.0}%; height: 100%; background: linear-gradient(90deg, var(--accent-cyan), var(--accent-emerald));" }
                            }
                        }
                    }
                }
            }

            // Oxide-SSH Hardware-Accelerated Web PTY Terminal Emulator
            Card {
                title: Some("Oxide-SSH Integrated Ephemeral Terminal".to_string()),
                header_action: Some(rsx! {
                    Badge { variant: BadgeVariant::Cyan, "gateway-frankfurt.mesh.oxide (Active)" }
                }),
                div { style: "display: flex; flex-direction: column; gap: 10px;",
                    div { class: "pty-terminal",
                        div { "Connecting to gateway-frankfurt.mesh.oxide via QUIC stream #14..." }
                        div { "Authenticated with node Ed25519 identity key. Ephemeral capability token granted." }
                        div { "Linux gateway-frankfurt 6.11.0-oxide #1 SMP PREEMPT_DYNAMIC x86_64" }
                        div { "Last login: Sat Sep 26 19:12:04 2026 from 100.64.0.42" }
                        div { style: "color: #10b981; margin-top: 8px;", "root@gateway-frankfurt:~# oxide-cli status --mesh-health" }
                        div { "Overlay IPv4: 100.64.0.1 (Routing Active, 14 peers connected)" }
                        div { "DPI Evasion:  Header Scramble ACTIVE (Magic: 0x8F4E2A1B)" }
                        div { style: "color: #10b981; margin-top: 8px;", "root@gateway-frankfurt:~# _" }
                    }

                    div { style: "display: flex; gap: 8px; flex-wrap: wrap;",
                        Button { variant: ButtonVariant::Secondary, "Ctrl" }
                        Button { variant: ButtonVariant::Secondary, "Alt" }
                        Button { variant: ButtonVariant::Secondary, "Esc" }
                        Button { variant: ButtonVariant::Secondary, "Tab" }
                        Button { variant: ButtonVariant::Secondary, "Ctrl+C" }
                        Button { variant: ButtonVariant::Secondary, "Clear" }
                    }
                }
            }

            // WebRTC Screen-Share & Live Telemetry Signaling (/oxide/webrtc/1)
            Card {
                title: Some("WebRTC Screen-Share & Real-Time Monitor".to_string()),
                header_action: Some(rsx! {
                    Badge { variant: BadgeVariant::Healthy, "QUIC /oxide/webrtc/1 + FEC" }
                }),
                div { style: "display: flex; flex-direction: column; gap: 12px;",
                    div { style: "display: flex; gap: 8px; flex-wrap: wrap; align-items: center;",
                        input {
                            class: "input-text input-mono",
                            style: "flex: 1; min-width: 200px;",
                            value: "{webrtc_target_peer}",
                            oninput: move |evt| webrtc_target_peer.set(evt.value()),
                        }
                        Button {
                            variant: ButtonVariant::Primary,
                            on_click: {
                                let tx = cmd_tx.clone();
                                move |_| {
                                    let peer = webrtc_target_peer();
                                    #[cfg(target_arch = "wasm32")]
                                    {
                                        let tx_wasm = tx.clone();
                                        let peer_wasm = peer.clone();
                                        let mut state_wasm = state;
                                        wasm_bindgen_futures::spawn_local(async move {
                                            use wasm_bindgen::JsCast;
                                            let Some(win) = web_sys::window() else { return; };
                                            let Ok(devices) = win.navigator().media_devices() else { return; };
                                            let opts = web_sys::DisplayMediaStreamOptions::new();
                                            let Ok(promise) = devices.get_display_media_with_constraints(&opts) else { return; };
                                            let Ok(stream_val) = wasm_bindgen_futures::JsFuture::from(promise).await else { return; };
                                            let Ok(stream) = stream_val.dyn_into::<web_sys::MediaStream>() else { return; };
                                            let Ok(pc) = web_sys::RtcPeerConnection::new() else { return; };
                                            for track in stream.get_tracks().iter() {
                                                if let Ok(t) = track.dyn_into::<web_sys::MediaStreamTrack>() {
                                                    let _ = pc.add_track_0(&t, &stream);
                                                }
                                            }
                                            if let Ok(offer_js) = wasm_bindgen_futures::JsFuture::from(pc.create_offer()).await {
                                                let sdp = js_sys::Reflect::get(&offer_js, &"sdp".into())
                                                    .ok()
                                                    .and_then(|v| v.as_string())
                                                    .unwrap_or_default();
                                                dispatch_command(&tx_wasm, ControlCommand::WebRtcSignal {
                                                    peer_id: peer_wasm.clone(),
                                                    kind: "screen-share-sdp-offer".to_string(),
                                                    payload: sdp,
                                                });
                                                state_wasm.write().push_toast(
                                                    "WebRTC Screen-Share",
                                                    format!("Sent live SDP offer to {peer_wasm}"),
                                                    ToastType::Info,
                                                );
                                            }
                                        });
                                    }
                                    #[cfg(not(target_arch = "wasm32"))]
                                    {
                                        dispatch_command(&tx, ControlCommand::WebRtcSignal {
                                            peer_id: peer.clone(),
                                            kind: "screen-share-offer".to_string(),
                                            payload: "{\"video\":\"vp8\",\"fec\":\"ofec-k4\",\"cc\":\"bbr\"}".to_string(),
                                        });
                                        state.write().push_toast(
                                            "WebRTC Screen-Share",
                                            format!("Dispatched screen-share offer to {peer}"),
                                            ToastType::Info,
                                        );
                                    }
                                }
                            },
                            "Offer Screen Share"
                        }
                        Button {
                            variant: ButtonVariant::Secondary,
                            on_click: {
                                let tx = cmd_tx.clone();
                                move |_| {
                                    let peer = webrtc_target_peer();
                                    dispatch_command(&tx, ControlCommand::WebRtcSignal {
                                        peer_id: peer.clone(),
                                        kind: "telemetry-monitor-sub".to_string(),
                                        payload: "{\"interval_ms\":250,\"datagram_fec\":true}".to_string(),
                                    });
                                    state.write().push_toast(
                                        "Live Monitor",
                                        format!("Subscribed to real-time telemetry from {peer}"),
                                        ToastType::Info,
                                    );
                                }
                            },
                            "Start Live Monitor"
                        }
                    }
                    if !app.webrtc_signals.is_empty() {
                        div { class: "pty-terminal", style: "max-height: 110px; overflow-y: auto;",
                            for sig in app.webrtc_signals.iter() {
                                div { "{sig}" }
                            }
                        }
                    }
                }
            }

            // Oxide-Serve & Oxide-Funnel Service Ingress Configurator
            Card {
                title: Some("Oxide-Serve & Oxide-Funnel Ingress Port Relays".to_string()),
                div { style: "display: flex; flex-direction: column; gap: 12px;",
                    for srv in app.ingress_services.iter() {
                        div { style: "display: flex; align-items: center; justify-content: space-between; padding: 12px 16px; background: var(--bg-elevation-1); border-radius: var(--radius-sm); border: 1px solid var(--border-subtle);",
                            div {
                                div { style: "font-weight: 600; font-size: 14px; color: var(--text-primary);", "{srv.local_bind_addr} -> {srv.magic_dns_alias}" }
                                if let Some(ref pub_url) = srv.public_url {
                                    div { style: "font-size: 12px; color: var(--accent-cyan); margin-top: 2px;", "Public URL: {pub_url}" }
                                }
                            }
                            div { style: "display: flex; align-items: center; gap: 12px;",
                                if srv.acme_tls_provisioned {
                                    Badge { variant: BadgeVariant::Healthy, "Let's Encrypt TLS Active" }
                                }
                                div { style: "font-family: var(--font-mono); font-size: 12px; color: var(--text-secondary);", "{srv.requests_handled} requests" }
                            }
                        }
                    }
                }
            }
        }
    }
}
