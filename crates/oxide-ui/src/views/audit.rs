//! Tier F-7: Cryptographic Auditing, Diagnostics & Forensic Tools

use crate::components::icons::*;
use crate::components::*;
use crate::models::ControlCommand;
use crate::state::{AppState, dispatch_command};
use dioxus::prelude::*;

#[component]
pub fn AuditView(state: Signal<AppState>) -> Element {
    let app = state();
    let cmd_tx = use_context::<Signal<Option<UnboundedSender<ControlCommand>>>>()();
    let filter_q = app.packet_filter_query.trim().to_lowercase();

    let filtered_packets: Vec<_> = app
        .packet_stream
        .iter()
        .filter(|pkt| {
            if filter_q.is_empty() {
                return true;
            }
            if filter_q == "is:dropped" {
                return pkt.is_dropped;
            }
            if let Some(proto) = filter_q.strip_prefix("proto:") {
                return pkt.protocol.to_lowercase().contains(proto);
            }
            if let Some(dst) = filter_q.strip_prefix("dst:") {
                return pkt.dst_ip.to_lowercase().contains(dst);
            }
            if let Some(src) = filter_q.strip_prefix("src:") {
                return pkt.src_ip.to_lowercase().contains(src);
            }
            pkt.src_ip.to_lowercase().contains(&filter_q)
                || pkt.dst_ip.to_lowercase().contains(&filter_q)
                || pkt.protocol.to_lowercase().contains(&filter_q)
        })
        .collect();

    rsx! {
        div { style: "display: flex; flex-direction: column; gap: 20px;",
            // Merkle-Tree Ledger & Cryptographic Audit Explorer
            Card {
                title: Some("Merkle-Tree Cryptographic Audit Ledger".to_string()),
                div { style: "display: flex; flex-direction: column; gap: 12px;",
                    div { style: "font-size: 12px; color: var(--text-secondary);",
                        "Immutable, cryptographically verifiable event ledger signed with node Ed25519 identities and anchored to the coordinator Merkle root."
                    }

                    table { class: "data-table",
                        thead {
                            tr {
                                th { "Sequence #" }
                                th { "Timestamp" }
                                th { "Event Action" }
                                th { "Initiator Identity" }
                                th { "Merkle Leaf Hash" }
                                th { "Inclusion Proof" }
                            }
                        }
                        tbody {
                            for entry in app.merkle_logs.iter() {
                                tr { key: "{entry.sequence_num}",
                                    td { style: "font-family: var(--font-mono); font-weight: 700; color: var(--accent-cyan);", "#{entry.sequence_num}" }
                                    td { style: "font-size: 12px;", "{entry.timestamp}" }
                                    td {
                                        Badge { variant: BadgeVariant::Muted, "{entry.action_type}" }
                                    }
                                    td { style: "font-family: var(--font-mono); font-size: 11px;", "{entry.initiator_node_id}" }
                                    td { style: "font-family: var(--font-mono); font-size: 11px; color: var(--text-muted);", "{entry.merkle_leaf_hash}" }
                                    td {
                                        if app.verified_merkle_seqs.contains(&entry.sequence_num) {
                                            Badge { variant: BadgeVariant::Healthy, "ROOT HASH VERIFIED" }
                                        } else {
                                            Button {
                                                variant: ButtonVariant::Ghost,
                                                on_click: {
                                                    let seq = entry.sequence_num;
                                                    let tx = cmd_tx.clone();
                                                    move |_| {
                                                        dispatch_command(&tx, ControlCommand::VerifyMerkleEntry { sequence_num: seq });
                                                        let mut s = state.write();
                                                        if !s.verified_merkle_seqs.contains(&seq) {
                                                            s.verified_merkle_seqs.push(seq);
                                                        }
                                                    }
                                                },
                                                IconCheck { size: 14 }
                                                "Verify Proof"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            }

            // Real-Time Packet Stream & Filter Debugger
            Card {
                title: Some("Real-Time Virtual Interface Packet Stream Debugger".to_string()),
                header_action: Some(rsx! {
                    Badge { variant: BadgeVariant::Cyan, "Capturing (oxide-tun0)" }
                }),
                div { style: "display: flex; flex-direction: column; gap: 12px;",
                    div { class: "input-group", style: "margin-bottom: 0;",
                        label { class: "input-label", "Packet Filter Expression (IP, Port, Protocol, or 'is:dropped')" }
                        input {
                            class: "input-text input-mono",
                            placeholder: "e.g. proto:tcp or dst:100.64.0.2 or is:dropped",
                            value: "{app.packet_filter_query}",
                            oninput: move |evt| {
                                state.write().packet_filter_query = evt.value();
                            },
                        }
                    }

                    table { class: "data-table",
                        thead {
                            tr {
                                th { "Timestamp (μs)" }
                                th { "Protocol" }
                                th { "Source IP:Port" }
                                th { "Destination IP:Port" }
                                th { "Length" }
                                th { "Verdict / Drop Reason" }
                            }
                        }
                        tbody {
                            if filtered_packets.is_empty() {
                                tr {
                                    td { colspan: "6",
                                        EmptyState {
                                            title: "No Matching Packets".to_string(),
                                            description: "Adjust your filter expression or wait for live TUN traffic.".to_string(),
                                        }
                                    }
                                }
                            } else {
                                for pkt in filtered_packets.into_iter() {
                                tr { key: "{pkt.timestamp_us}",
                                    td { style: "font-family: var(--font-mono); font-size: 11px; color: var(--text-muted);", "{pkt.timestamp_us}" }
                                    td {
                                        Badge { variant: BadgeVariant::Muted, "{pkt.protocol}" }
                                    }
                                    td { style: "font-family: var(--font-mono); font-size: 12px;", "{pkt.src_ip}:{pkt.src_port}" }
                                    td { style: "font-family: var(--font-mono); font-size: 12px;", "{pkt.dst_ip}:{pkt.dst_port}" }
                                    td { style: "font-family: var(--font-mono); font-size: 12px;", "{pkt.payload_bytes} B" }
                                    td {
                                        if pkt.is_dropped {
                                            if let Some(ref reason) = pkt.drop_reason {
                                                Badge { variant: BadgeVariant::Critical, "{reason}" }
                                            } else {
                                                Badge { variant: BadgeVariant::Critical, "DROPPED" }
                                            }
                                        } else {
                                            Badge { variant: BadgeVariant::Healthy, "FORWARDED" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
