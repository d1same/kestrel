use crate::state::{ActiveSession, AppState, ConnectedAgent, OutgoingWs};
use axum::extract::ws::{Message, WebSocket};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use kestrel_crypto::verify_ed25519_b64;
use kestrel_proto::{AccessMode, SignalMessage};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{info, warn};

/// Extract session_id from a raw binary E2EE frame header: [0x4B][sid_len][session_id_utf8]...
fn extract_binary_session_id(data: &[u8]) -> Option<&str> {
    if data.len() < 13 || data[0] != 0x4B {
        return None;
    }
    let sid_len = data[1] as usize;
    if data.len() < 2 + sid_len + 9 {
        return None;
    }
    std::str::from_utf8(&data[2..2 + sid_len]).ok()
}

/// Handle outbound WebSocket connection from a Host Agent (`kestrel-agent` or `kestrel-quicksupport`).
pub async fn handle_agent_ws(socket: WebSocket, state: Arc<AppState>, remote_ip: String) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<OutgoingWs>();

    let writer = tokio::spawn(async move {
        while let Some(out) = rx.recv().await {
            let res = match out {
                OutgoingWs::Signal(msg) => match serde_json::to_string(&msg) {
                    Ok(text) => ws_tx.send(Message::Text(text.into())).await,
                    Err(_) => continue,
                },
                OutgoingWs::Binary(bin) => ws_tx.send(Message::Binary(bin.into())).await,
            };
            if res.is_err() {
                break;
            }
        }
    });

    let mut registered_device_id: Option<String> = None;

    while let Some(Ok(frame)) = ws_rx.next().await {
        match frame {
            // Fast-path: relay opaque binary E2EE video frames directly without JSON/Base64 parsing.
            Message::Binary(bytes) => {
                let raw = bytes.to_vec();
                if let Some(sid) = extract_binary_session_id(&raw) {
                    if let Some(sess) = state.sessions.get(sid) {
                        sess.frames_relayed.fetch_add(1, Ordering::Relaxed);
                        let _ = sess.client_tx.send(OutgoingWs::Binary(raw));
                    }
                }
                continue;
            }
            Message::Close(_) => break,
            Message::Text(t) => {
                let text = t.to_string();
                let Ok(msg) = serde_json::from_str::<SignalMessage>(&text) else {
                    let _ = tx.send(OutgoingWs::Signal(SignalMessage::Error {
                        message: "malformed signal message".into(),
                    }));
                    continue;
                };

                match msg {
                    SignalMessage::AgentHello {
                        protocol_version: _,
                        device_id,
                        name,
                        os,
                        os_version,
                        arch,
                        public_key_b64,
                        access_mode,
                        enroll_token,
                        pairing_code,
                        capabilities,
                        timestamp,
                        signature_b64,
                    } => {
                        let now = Utc::now().timestamp();
                        if (now - timestamp).abs() > 300 {
                            let _ = tx.send(OutgoingWs::Signal(SignalMessage::Error {
                                message: "clock skew too large".into(),
                            }));
                            break;
                        }
                        let sign_msg = format!("{}|{}", device_id, timestamp);
                        if verify_ed25519_b64(&public_key_b64, sign_msg.as_bytes(), &signature_b64)
                            .is_err()
                        {
                            warn!(device_id = %device_id, "agent failed Ed25519 identity proof");
                            let _ = tx.send(OutgoingWs::Signal(SignalMessage::Error {
                                message: "invalid Ed25519 identity signature".into(),
                            }));
                            break;
                        }

                        let mut authorized = false;
                        if let Ok(Some(existing)) = state.db.get_device(&device_id) {
                            if existing.public_key_b64 == public_key_b64 {
                                authorized = true;
                            } else {
                                let _ = tx.send(OutgoingWs::Signal(SignalMessage::Error {
                                    message: "device_id public key mismatch (possible spoofing)"
                                        .into(),
                                }));
                                break;
                            }
                        }
                        if !authorized {
                            let current_enroll = state.current_enroll_token();
                            if let Some(ref tok) = enroll_token {
                                if tok == &current_enroll {
                                    authorized = true;
                                } else if let Ok(Some(link)) = state.db.get_support_link(tok) {
                                    if let Ok(exp) =
                                        chrono::DateTime::parse_from_rfc3339(&link.expires_at)
                                    {
                                        if exp.with_timezone(&Utc) > Utc::now() {
                                            if access_mode == AccessMode::Permanent
                                                && !link.allow_permanent
                                            {
                                                let _ = tx.send(OutgoingWs::Signal(
                                                    SignalMessage::Error {
                                                        message: "support link does not allow permanent enrollment".into(),
                                                    },
                                                ));
                                                break;
                                            }
                                            let _ = state.db.increment_support_link_use(tok);
                                            authorized = true;
                                        }
                                    }
                                }
                            }
                        }

                        if !authorized {
                            let _ = tx.send(OutgoingWs::Signal(SignalMessage::Error {
                                message: "unauthorized agent: invalid enrollment or support token"
                                    .into(),
                            }));
                            break;
                        }

                        let agent = ConnectedAgent {
                            device_id: device_id.clone(),
                            name: name.clone(),
                            os,
                            os_version,
                            arch,
                            public_key_b64,
                            access_mode,
                            capabilities,
                            pairing_code,
                            telemetry: None,
                            latency_ms: Some(6),
                            remote_ip: remote_ip.clone(),
                            tx: tx.clone(),
                        };
                        state.persist_connected_agent(&agent);
                        state.agents.insert(device_id.clone(), agent);
                        registered_device_id = Some(device_id.clone());

                        let _ = state.db.append_audit(
                            &name,
                            "agent_connected",
                            Some(&device_id),
                            Some(&remote_ip),
                            &format!("mode={:?}", access_mode),
                        );
                        info!(device_id = %device_id, name = %name, "agent connected");

                        let _ = tx.send(OutgoingWs::Signal(SignalMessage::AgentRegistered {
                            device_id,
                            server_time: Utc::now().timestamp(),
                        }));
                    }

                    SignalMessage::AgentHeartbeat {
                        device_id,
                        telemetry,
                        capabilities,
                    } => {
                        if let Some(mut entry) = state.agents.get_mut(&device_id) {
                            entry.telemetry = Some(telemetry);
                            entry.capabilities = capabilities;
                            let snapshot = entry.clone();
                            drop(entry);
                            state.persist_connected_agent(&snapshot);
                        }
                    }

                    SignalMessage::SessionAccept { ref session_id, .. }
                    | SignalMessage::SessionReject { ref session_id, .. }
                    | SignalMessage::RelayCiphertext { ref session_id, .. }
                    | SignalMessage::SessionClose { ref session_id, .. } => {
                        let sid = session_id.clone();
                        if let Some(sess) = state.sessions.get(&sid) {
                            if matches!(msg, SignalMessage::RelayCiphertext { .. }) {
                                sess.frames_relayed.fetch_add(1, Ordering::Relaxed);
                            }
                            let _ = sess.client_tx.send(OutgoingWs::Signal(msg.clone()));
                        }
                        if matches!(
                            msg,
                            SignalMessage::SessionReject { .. } | SignalMessage::SessionClose { .. }
                        ) {
                            state.sessions.remove(&sid);
                        }
                    }

                    SignalMessage::Ping { nonce } => {
                        let _ = tx.send(OutgoingWs::Signal(SignalMessage::Pong { nonce }));
                    }

                    _ => {}
                }
            }
            _ => continue,
        }
    }

    if let Some(dev_id) = registered_device_id {
        state.agents.remove(&dev_id);
        let to_close: Vec<String> = state
            .sessions
            .iter()
            .filter(|e| e.value().device_id == dev_id)
            .map(|e| e.key().clone())
            .collect();
        for sid in to_close {
            if let Some((_, sess)) = state.sessions.remove(&sid) {
                let _ = sess.client_tx.send(OutgoingWs::Signal(SignalMessage::SessionClose {
                    session_id: sid,
                    reason: "host agent disconnected".into(),
                }));
            }
        }
        let _ = state.db.append_audit(
            &dev_id,
            "agent_disconnected",
            Some(&dev_id),
            Some(&remote_ip),
            "socket closed",
        );
        info!(device_id = %dev_id, "agent disconnected");
    }

    writer.abort();
}

/// Handle authenticated WebSocket connection from a Web / Android Controller.
pub async fn handle_client_ws(
    socket: WebSocket,
    state: Arc<AppState>,
    username: String,
    remote_ip: String,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<OutgoingWs>();

    let writer = tokio::spawn(async move {
        while let Some(out) = rx.recv().await {
            let res = match out {
                OutgoingWs::Signal(msg) => match serde_json::to_string(&msg) {
                    Ok(text) => ws_tx.send(Message::Text(text.into())).await,
                    Err(_) => continue,
                },
                OutgoingWs::Binary(bin) => ws_tx.send(Message::Binary(bin.into())).await,
            };
            if res.is_err() {
                break;
            }
        }
    });

    let mut owned_sessions: Vec<String> = Vec::new();

    while let Some(Ok(frame)) = ws_rx.next().await {
        match frame {
            Message::Binary(bytes) => {
                let raw = bytes.to_vec();
                if let Some(sid) = extract_binary_session_id(&raw) {
                    if let Some(sess) = state.sessions.get(sid) {
                        sess.frames_relayed.fetch_add(1, Ordering::Relaxed);
                        let _ = sess.agent_tx.send(OutgoingWs::Binary(raw));
                    }
                }
                continue;
            }
            Message::Close(_) => break,
            Message::Text(t) => {
                let text = t.to_string();
                let Ok(msg) = serde_json::from_str::<SignalMessage>(&text) else {
                    let _ = tx.send(OutgoingWs::Signal(SignalMessage::Error {
                        message: "malformed signal message".into(),
                    }));
                    continue;
                };

                match msg {
                    SignalMessage::SessionRequest {
                        session_id,
                        target_device_id,
                        controller_name,
                        client_eph_pub_b64,
                        requested_caps,
                        pairing_code,
                    } => {
                        let Some(agent) = state.agents.get(&target_device_id).map(|a| a.clone())
                        else {
                            let _ = tx.send(OutgoingWs::Signal(SignalMessage::SessionReject {
                                session_id,
                                reason: "target device is offline".into(),
                            }));
                            continue;
                        };

                        if let Some(ref expected_code) = agent.pairing_code {
                            let provided = pairing_code
                                .as_deref()
                                .unwrap_or("")
                                .replace([' ', '-'], "");
                            if provided != *expected_code {
                                let _ = tx.send(OutgoingWs::Signal(SignalMessage::SessionReject {
                                    session_id,
                                    reason: "invalid 6-digit Quick Support pairing code".into(),
                                }));
                                continue;
                            }
                        }

                        let active = ActiveSession {
                            device_id: target_device_id.clone(),
                            agent_tx: agent.tx.clone(),
                            client_tx: tx.clone(),
                            frames_relayed: Arc::new(AtomicU64::new(0)),
                        };
                        state.sessions.insert(session_id.clone(), active);
                        owned_sessions.push(session_id.clone());

                        let _ = state.db.append_audit(
                            &username,
                            "session_started",
                            Some(&target_device_id),
                            Some(&remote_ip),
                            &format!("session_id={} (blind E2EE)", session_id),
                        );

                        let _ = agent.tx.send(OutgoingWs::Signal(SignalMessage::SessionRequest {
                            session_id,
                            target_device_id,
                            controller_name: if controller_name.is_empty() {
                                username.clone()
                            } else {
                                controller_name
                            },
                            client_eph_pub_b64,
                            requested_caps,
                            pairing_code,
                        }));
                    }

                    SignalMessage::RelayCiphertext { ref session_id, .. } => {
                        if let Some(sess) = state.sessions.get(session_id) {
                            sess.frames_relayed.fetch_add(1, Ordering::Relaxed);
                            let _ = sess.agent_tx.send(OutgoingWs::Signal(msg));
                        }
                    }

                    SignalMessage::SessionClose {
                        ref session_id,
                        ref reason,
                    } => {
                        if let Some((_, sess)) = state.sessions.remove(session_id) {
                            let _ = sess.agent_tx.send(OutgoingWs::Signal(
                                SignalMessage::SessionClose {
                                    session_id: session_id.clone(),
                                    reason: reason.clone(),
                                },
                            ));
                            let _ = state.db.append_audit(
                                &username,
                                "session_closed",
                                Some(&sess.device_id),
                                Some(&remote_ip),
                                &format!(
                                    "session_id={} frames={} reason={}",
                                    session_id,
                                    sess.frames_relayed.load(Ordering::Relaxed),
                                    reason
                                ),
                            );
                        }
                    }

                    SignalMessage::Ping { nonce } => {
                        let _ = tx.send(OutgoingWs::Signal(SignalMessage::Pong { nonce }));
                    }

                    _ => {}
                }
            }
            _ => continue,
        }
    }

    for sid in owned_sessions {
        if let Some((_, sess)) = state.sessions.remove(&sid) {
            let _ = sess.agent_tx.send(OutgoingWs::Signal(SignalMessage::SessionClose {
                session_id: sid,
                reason: "controller disconnected".into(),
            }));
        }
    }

    writer.abort();
}
