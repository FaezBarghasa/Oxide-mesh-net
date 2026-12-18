//! IPC & WebSocket state delta reconciler for oxide-ui <-> oxide-daemon

use crate::components::toast::ToastType;
use crate::models::{
    ControlAck, ControlCommand, DaemonStateDelta, WsConnectionStatus, WsServerFrame,
};
use crate::state::AppState;
use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};

#[derive(Debug, Clone)]
pub struct IpcBridgeConfig {
    pub ws_url: String,
    pub bearer_token: Option<String>,
    pub reconnect_base_ms: u64,
    pub max_reconnect_ms: u64,
}

impl Default for IpcBridgeConfig {
    fn default() -> Self {
        let token = std::env::var("OXIDE_CONTROL_TOKEN").ok();
        let ws_url = std::env::var("OXIDE_WS_URL")
            .unwrap_or_else(|_| "ws://127.0.0.1:9090/api/v1/ws/control".to_string());
        Self {
            ws_url,
            bearer_token: token,
            reconnect_base_ms: 500,
            max_reconnect_ms: 15_000,
        }
    }
}

pub struct StateReconciler;

impl StateReconciler {
    pub fn decode_delta_postcard(bytes: &[u8]) -> Result<DaemonStateDelta, postcard::Error> {
        postcard::from_bytes(bytes)
    }

    pub fn decode_delta_json(text: &str) -> Result<DaemonStateDelta, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn decode_frame_postcard(bytes: &[u8]) -> Result<WsServerFrame, postcard::Error> {
        postcard::from_bytes(bytes)
    }

    pub fn decode_frame_json(text: &str) -> Result<WsServerFrame, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn encode_command_postcard(cmd: &ControlCommand) -> Result<Vec<u8>, postcard::Error> {
        postcard::to_allocvec(cmd)
    }

    pub fn encode_command_json(cmd: &ControlCommand) -> Result<String, serde_json::Error> {
        serde_json::to_string(cmd)
    }

    pub fn compute_backoff_delay_ms(attempt: u32, base_ms: u64, max_ms: u64) -> u64 {
        let multiplier = 1u64.checked_shl(attempt.min(10)).unwrap_or(1024);
        base_ms.saturating_mul(multiplier).min(max_ms)
    }

    pub fn apply_delta(state: &mut AppState, delta: DaemonStateDelta) {
        state.ws_status = WsConnectionStatus::Connected;
        state.is_reconnecting = false;
        state.reconnect_attempts = 0;
        state.node_state = delta.node_state;
        state.telemetry = delta.telemetry;
        state.port_hop_state.emergency_wss_fallback_active = delta.emergency_transport_active;

        if let Some(peers) = delta.peers {
            state.active_peers = peers;
        }
        if let Some(acl) = delta.acl_cells {
            state.acl_cells = acl;
        }
        if let Some(logs) = delta.merkle_logs {
            state.merkle_logs = logs;
        }
        if let Some(pkts) = delta.packet_stream {
            state.packet_stream = pkts;
        }
        if let Some(fp) = delta.footprint {
            state.runtime_footprint = fp;
        }
        if let Some(exit_id) = delta.active_exit_node {
            for e in &mut state.exit_nodes {
                e.is_active = e.id == exit_id;
            }
        }
    }

    pub fn apply_ack(state: &mut AppState, ack: ControlAck) {
        if let Some(dns) = ack.dns_resolution {
            state.dns_query_result = Some(dns);
        }
        if let Some(seq) = ack.verified_merkle_seq
            && !state.verified_merkle_seqs.contains(&seq)
        {
            state.verified_merkle_seqs.push(seq);
        }
        if let Some(pty_out) = ack.pty_output {
            state.pty_lines.push(pty_out);
            if state.pty_lines.len() > 200 {
                let overflow = state.pty_lines.len() - 200;
                state.pty_lines.drain(0..overflow);
            }
        }
        let kind = if ack.ok {
            ToastType::Success
        } else {
            ToastType::Error
        };
        if !ack.message.is_empty() {
            state.push_toast(
                if ack.ok {
                    "Daemon Synced"
                } else {
                    "Command Rejected"
                },
                ack.message,
                kind,
            );
        }
    }
}

pub fn create_command_channel() -> (
    UnboundedSender<ControlCommand>,
    UnboundedReceiver<ControlCommand>,
) {
    mpsc::unbounded()
}

pub fn dispatch_command(tx: &Option<UnboundedSender<ControlCommand>>, cmd: ControlCommand) {
    if let Some(sender) = tx {
        let _ = sender.unbounded_send(cmd);
    }
}

#[cfg(target_arch = "wasm32")]
pub async fn run_ws_bridge(
    mut state: dioxus::prelude::Signal<AppState>,
    mut cmd_rx: UnboundedReceiver<ControlCommand>,
    config: IpcBridgeConfig,
) {
    use dioxus::prelude::WritableExt;
    use futures_util::StreamExt;
    use wasm_bindgen::{JsCast, closure::Closure};
    use web_sys::{BinaryType, MessageEvent, WebSocket};

    let Ok(ws) = WebSocket::new(&config.ws_url) else {
        state.write().ws_status = WsConnectionStatus::Disconnected;
        return;
    };
    ws.set_binary_type(BinaryType::Arraybuffer);

    let onmessage = Closure::<dyn FnMut(MessageEvent)>::new(move |evt: MessageEvent| {
        if let Ok(abuf) = evt.data().dyn_into::<js_sys::ArrayBuffer>() {
            let u8_arr = js_sys::Uint8Array::new(&abuf);
            let bytes = u8_arr.to_vec();
            if let Ok(frame) = StateReconciler::decode_frame_postcard(&bytes) {
                let mut s = state.write();
                match frame {
                    WsServerFrame::Delta(d) => StateReconciler::apply_delta(&mut s, *d),
                    WsServerFrame::Ack(a) => StateReconciler::apply_ack(&mut s, a),
                    WsServerFrame::WebRtcSignal {
                        from_peer, kind, ..
                    } => {
                        s.webrtc_signals.push(format!("[{from_peer}] {kind}"));
                        if s.webrtc_signals.len() > 32 {
                            let overflow = s.webrtc_signals.len() - 32;
                            s.webrtc_signals.drain(0..overflow);
                        }
                    }
                }
            }
        } else if let Some(txt) = evt.data().as_string() {
            if let Ok(frame) = StateReconciler::decode_frame_json(&txt) {
                let mut s = state.write();
                match frame {
                    WsServerFrame::Delta(d) => StateReconciler::apply_delta(&mut s, *d),
                    WsServerFrame::Ack(a) => StateReconciler::apply_ack(&mut s, a),
                    WsServerFrame::WebRtcSignal {
                        from_peer, kind, ..
                    } => {
                        s.webrtc_signals.push(format!("[{from_peer}] {kind}"));
                        if s.webrtc_signals.len() > 32 {
                            let overflow = s.webrtc_signals.len() - 32;
                            s.webrtc_signals.drain(0..overflow);
                        }
                    }
                }
            }
        }
    });
    ws.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
    onmessage.forget();

    while let Some(cmd) = cmd_rx.next().await {
        if let Ok(bytes) = StateReconciler::encode_command_postcard(&cmd) {
            let _ = ws.send_with_u8_array(&bytes);
        }
    }
}

#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "desktop", feature = "server")
))]
pub async fn run_ws_bridge(
    mut state: dioxus::prelude::Signal<AppState>,
    mut cmd_rx: UnboundedReceiver<ControlCommand>,
    config: IpcBridgeConfig,
) {
    use dioxus::prelude::WritableExt;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

    let mut attempt: u32 = 0;

    loop {
        let mut req = match config.ws_url.clone().into_client_request() {
            Ok(r) => r,
            Err(err) => {
                let mut s = state.write();
                s.ws_status = WsConnectionStatus::Disconnected;
                s.push_toast("WS URL Invalid", err.to_string(), ToastType::Error);
                return;
            }
        };
        if let Some(ref token) = config.bearer_token
            && let Ok(val) = format!("Bearer {token}").parse()
        {
            req.headers_mut().insert("Authorization", val);
        }

        match tokio_tungstenite::connect_async(req).await {
            Ok((ws_stream, _)) => {
                attempt = 0;
                {
                    let mut s = state.write();
                    s.ws_status = WsConnectionStatus::Connected;
                    s.is_reconnecting = false;
                    s.reconnect_attempts = 0;
                }
                let (mut sink, mut stream) = ws_stream.split();
                if let Ok(bytes) =
                    StateReconciler::encode_command_postcard(&ControlCommand::RequestSnapshot)
                {
                    let _ = sink.send(Message::Binary(bytes.into())).await;
                }

                loop {
                    tokio::select! {
                        maybe_cmd = cmd_rx.next() => {
                            let Some(cmd) = maybe_cmd else { return; };
                            if let Ok(bytes) = StateReconciler::encode_command_postcard(&cmd)
                                && sink.send(Message::Binary(bytes.into())).await.is_err()
                            {
                                break;
                            }
                        }
                        maybe_msg = stream.next() => {
                            match maybe_msg {
                                Some(Ok(Message::Binary(bin))) => {
                                    if let Ok(frame) = StateReconciler::decode_frame_postcard(&bin) {
                                        let mut s = state.write();
                                        match frame {
                                            WsServerFrame::Delta(d) => StateReconciler::apply_delta(&mut s, *d),
                                            WsServerFrame::Ack(a) => StateReconciler::apply_ack(&mut s, a),
                                            WsServerFrame::WebRtcSignal { from_peer, kind, .. } => {
                                                s.webrtc_signals.push(format!("[{from_peer}] {kind}"));
                                                if s.webrtc_signals.len() > 32 {
                                                    let overflow = s.webrtc_signals.len() - 32;
                                                    s.webrtc_signals.drain(0..overflow);
                                                }
                                            }
                                        }
                                    } else if let Ok(delta) = StateReconciler::decode_delta_postcard(&bin) {
                                        let mut s = state.write();
                                        StateReconciler::apply_delta(&mut s, delta);
                                    }
                                }
                                Some(Ok(Message::Text(txt))) => {
                                    if let Ok(frame) = StateReconciler::decode_frame_json(&txt) {
                                        let mut s = state.write();
                                        match frame {
                                            WsServerFrame::Delta(d) => StateReconciler::apply_delta(&mut s, *d),
                                            WsServerFrame::Ack(a) => StateReconciler::apply_ack(&mut s, a),
                                            WsServerFrame::WebRtcSignal { from_peer, kind, .. } => {
                                                s.webrtc_signals.push(format!("[{from_peer}] {kind}"));
                                                if s.webrtc_signals.len() > 32 {
                                                    let overflow = s.webrtc_signals.len() - 32;
                                                    s.webrtc_signals.drain(0..overflow);
                                                }
                                            }
                                        }
                                    } else if let Ok(delta) = StateReconciler::decode_delta_json(&txt) {
                                        let mut s = state.write();
                                        StateReconciler::apply_delta(&mut s, delta);
                                    }
                                }
                                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                                _ => {}
                            }
                        }
                    }
                }
            }
            Err(_) => {
                attempt = attempt.saturating_add(1);
                let delay = StateReconciler::compute_backoff_delay_ms(
                    attempt,
                    config.reconnect_base_ms,
                    config.max_reconnect_ms,
                );
                {
                    let mut s = state.write();
                    s.ws_status = WsConnectionStatus::Reconnecting;
                    s.is_reconnecting = true;
                    s.reconnect_attempts = attempt;
                }
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
        }
    }
}
