//! Live SVG Mesh Topology Canvas showing local node & peer transport vectors

use crate::components::EmptyState;
use crate::models::{PeerCardData, PeerConnectionVector};
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct MeshTopologyProps {
    pub local_ip: String,
    pub peers: Vec<PeerCardData>,
    pub on_select_peer: EventHandler<PeerCardData>,
}

#[component]
pub fn MeshTopology(props: MeshTopologyProps) -> Element {
    if props.peers.is_empty() {
        return rsx! {
            EmptyState {
                title: "No Active Mesh Peers".to_string(),
                description: "Waiting for daemon peer discovery or Noise_IK handshakes over QUIC.".to_string(),
            }
        };
    }

    let cx = 320.0f64;
    let cy = 120.0f64;
    let total = props.peers.len().max(1);

    rsx! {
        div { class: "topology-canvas", role: "img", aria_label: "Live mesh network topology graph",
            svg {
                view_box: "0 0 640 240",
                width: "100%",
                height: "100%",
                // Concentric telemetry rings
                circle { cx: "320", cy: "120", r: "88", fill: "none", stroke: "var(--border-subtle)", stroke_width: "1", stroke_dasharray: "3 4" }
                circle { cx: "320", cy: "120", r: "48", fill: "none", stroke: "var(--border-subtle)", stroke_width: "1" }

                for (idx, peer) in props.peers.iter().enumerate() {
                    {
                        let angle = (idx as f64 / total as f64) * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2;
                        let px = cx + 190.0 * angle.cos();
                        let py = cy + 78.0 * angle.sin();
                        let (stroke, dash) = match peer.connection_vector {
                            PeerConnectionVector::DirectP2P => ("var(--accent-emerald)", ""),
                            PeerConnectionVector::MasqueRelayed => ("var(--accent-amber)", "6 4"),
                            PeerConnectionVector::FallbackWss => ("var(--accent-violet)", "3 3"),
                        };
                        let peer_clone = peer.clone();
                        rsx! {
                            g { key: "{peer.id}",
                                line {
                                    x1: "{cx}",
                                    y1: "{cy}",
                                    x2: "{px:.1}",
                                    y2: "{py:.1}",
                                    stroke: "{stroke}",
                                    stroke_width: "2",
                                    stroke_dasharray: "{dash}",
                                    opacity: "0.78",
                                }
                                g {
                                    style: "cursor: pointer;",
                                    onclick: move |_| props.on_select_peer.call(peer_clone.clone()),
                                    circle {
                                        cx: "{px:.1}",
                                        cy: "{py:.1}",
                                        r: "14",
                                        fill: "var(--bg-elevation-2)",
                                        stroke: "{stroke}",
                                        stroke_width: "2",
                                    }
                                    text {
                                        x: "{px:.1}",
                                        y: "{py + 28.0:.1}",
                                        text_anchor: "middle",
                                        fill: "var(--text-primary)",
                                        font_size: "11",
                                        font_family: "var(--font-mono)",
                                        "{peer.hostname.split('.').next().unwrap_or(&peer.hostname)}"
                                    }
                                    text {
                                        x: "{px:.1}",
                                        y: "{py + 41.0:.1}",
                                        text_anchor: "middle",
                                        fill: "var(--text-muted)",
                                        font_size: "10",
                                        font_family: "var(--font-mono)",
                                        "{peer.rtt_ms:.1}ms"
                                    }
                                }
                            }
                        }
                    }
                }

                // Local center node
                circle { cx: "320", cy: "120", r: "20", fill: "var(--bg-surface)", stroke: "var(--accent-cyan)", stroke_width: "2.5" }
                text {
                    x: "320",
                    y: "124",
                    text_anchor: "middle",
                    fill: "var(--accent-cyan)",
                    font_size: "10",
                    font_weight: "700",
                    font_family: "var(--font-mono)",
                    "LOCAL"
                }
                text {
                    x: "320",
                    y: "154",
                    text_anchor: "middle",
                    fill: "var(--text-secondary)",
                    font_size: "10",
                    font_family: "var(--font-mono)",
                    "{props.local_ip}"
                }
            }
        }
    }
}
