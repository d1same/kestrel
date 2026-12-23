use crate::state::{
    ActiveSession, AppState, ConnectedAgent, OutgoingWs, RmmReply, WS_MEDIA_QUEUE_CAPACITY,
    WS_QUEUE_CAPACITY,
};
use crate::webhooks::notify_webhook;
use axum::extract::ws::{Message, WebSocket};
use chrono::{DateTime, Duration, Utc};
use dashmap::mapref::entry::Entry;
use futures_util::{SinkExt, StreamExt};
use kestrel_crypto::{constant_time_str_eq, derive_device_id_from_pub_b64, verify_ed25519_b64};
use kestrel_proto::{AccessMode, DeviceTelemetry, SignalMessage};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};

static NEXT_AGENT_CONN_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_CLIENT_CONN_ID: AtomicU64 = AtomicU64::new(1);

fn sanitize_str(s: String, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn sanitize_telemetry(mut t: DeviceTelemetry) -> DeviceTelemetry {
    t.monitors.truncate(16);
    for m in &mut t.monitors {
        m.name = sanitize_str(std::mem::take(&mut m.name), 64);
    }
    t.mac_addresses.truncate(16);
    for mac in &mut t.mac_addresses {
        *mac = sanitize_str(std::mem::take(mac), 32);
    }
    // Strip legacy idle thumbnails so /api/devices stays lightweight even for older agents
    t.preview_jpeg_b64 = None;
    if let Some(ref mut b) = t.agent_build {
        *b = sanitize_str(std::mem::take(b), 64);
    }
    t
}

/// Extract session_id from a raw binary E2EE frame header: [0x4B][sid_len][session_id_utf8]...
fn extract_binary_session_id(data: &[u8]) -> Option<&str> {
    if data.len() < 13 || data[0] != 0x4B {
        return None;
    }
    let sid_len = data[1] as usize;
    if sid_len == 0 || sid_len > 64 || data.len() < 2 + sid_len + 9 {
        return None;
    }
    std::str::from_utf8(&data[2..2 + sid_len]).ok()
}

fn is_valid_session_id(sid: &str) -> bool {
    !sid.is_empty()
        && sid.len() <= 64
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Handle outbound WebSocket connection from a Host Agent (`kestrel-agent` or `kestrel-quicksupport`).
pub async fn handle_agent_ws(socket: WebSocket, state: Arc<AppState>, remote_ip: String) {
    let conn_id = NEXT_AGENT_CONN_ID.fetch_add(1, Ordering::Relaxed);
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut rx) = mpsc::channel::<OutgoingWs>(WS_QUEUE_CAPACITY);

    let mut writer = tokio::spawn(async move {
        let mut batch = Vec::with_capacity(8);
        while let Some(first) = rx.recv().await {
            batch.clear();
            batch.push(first);
            while batch.len() < 8 {
                match rx.try_recv() {
                    Ok(next) => batch.push(next),
                    Err(_) => break,
                }
            }
            let mut write_failed = false;
            for out in batch.drain(..) {
                let res = match out {
                    OutgoingWs::Signal(msg) => match serde_json::to_string(&msg) {
                        Ok(text) => ws_tx.feed(Message::Text(text.into())).await,
                        Err(_) => continue,
                    },
                    OutgoingWs::Binary(bin) => ws_tx.feed(Message::Binary(bin)).await,
                    OutgoingWs::Ping(payload) => ws_tx.feed(Message::Ping(payload)).await,
                };
                if res.is_err() {
                    write_failed = true;
                    break;
                }
            }
            if write_failed || ws_tx.flush().await.is_err() {
                break;
            }
        }
    });

    let mut registered_device_id: Option<String> = None;
    let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(30));
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_activity = std::time::Instant::now();
    // Hard wall-clock deadline (10s) for unauthenticated sockets to complete AgentHello;
    // Ping/Pong or malformed frames CANNOT extend this deadline.
    let auth_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut unauth_permit = Some(match Arc::clone(&state.unauth_agent_sem).try_acquire_owned() {
        Ok(p) => p,
        Err(_) => {
            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                message: "server busy: too many pending agent handshakes".into(),
            }));
            drop(tx);
            let _ = writer.await;
            return;
        }
    });

    loop {
        let maybe_frame = tokio::select! {
            _ = tokio::time::sleep_until(auth_deadline), if registered_device_id.is_none() => {
                warn!(conn_id, remote_ip = %remote_ip, "closing unauthenticated /ws/agent socket after 10s handshake timeout");
                break;
            }
            _ = &mut writer => {
                break;
            }
            _ = keepalive.tick() => {
                if last_activity.elapsed() > std::time::Duration::from_secs(90) {
                    tracing::warn!(
                        device_id = ?registered_device_id,
                        conn_id,
                        "evicting unresponsive/half-open agent WebSocket after 90s idle"
                    );
                    break;
                }
                if matches!(
                    tx.try_send(OutgoingWs::Ping(axum::body::Bytes::from_static(b"ksl"))),
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_))
                ) {
                    break;
                }
                continue;
            }
            frame = ws_rx.next() => frame,
        };
        let Some(Ok(frame)) = maybe_frame else {
            break;
        };
        // Only refresh idle timer once authenticated; pre-auth sockets are strictly bounded by auth_deadline.
        if registered_device_id.is_some() {
            last_activity = std::time::Instant::now();
        }
        match frame {
            Message::Pong(_) | Message::Ping(_) => continue,
            // Zero-copy fast-path: relay opaque binary E2EE frames ONLY from authenticated, session-owning agents.
            Message::Binary(bytes) => {
                let Some(ref my_dev_id) = registered_device_id else {
                    break;
                };
                if let Some(sid) = extract_binary_session_id(&bytes) {
                    let dead_sid = if let Some(sess) = state.sessions.get(sid) {
                        if sess.device_id == *my_dev_id && sess.agent_conn_id == conn_id {
                            sess.frames_relayed.fetch_add(1, Ordering::Relaxed);
                            let key = sess.key();
                            // Route binary media through the bounded 6-frame media lane so slow
                            // links drop stale frames immediately instead of queueing 4-6s of lag!
                            match sess.client_media_tx.try_send(OutgoingWs::Binary(bytes)) {
                                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                                    Some(key.clone())
                                }
                                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                    sess.media_dropped.fetch_add(1, Ordering::Relaxed);
                                    None
                                }
                                Ok(()) => None,
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(dead) = dead_sid {
                        state
                            .sessions
                            .remove_if(&dead, |_, s| s.agent_conn_id == conn_id);
                        let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionClose {
                            session_id: dead,
                            reason: "controller disconnected".into(),
                        }));
                    }
                }
                continue;
            }
            Message::Close(_) => break,
            Message::Text(t) => {
                if registered_device_id.is_none() && t.len() > 64 * 1024 {
                    warn!(conn_id, bytes = t.len(), "closing unauthenticated /ws/agent socket exceeding 64 KiB pre-auth frame cap");
                    break;
                }
                let Ok(msg) = serde_json::from_str::<SignalMessage>(t.as_str()) else {
                    let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                        message: "malformed signal message".into(),
                    }));
                    if registered_device_id.is_none() {
                        break;
                    }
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
                        if registered_device_id.is_some() {
                            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                                message: "duplicate AgentHello rejected".into(),
                            }));
                            break;
                        }

                        if !state.auth.check_rate_limit(&format!("agent_hello:{}", remote_ip), 60, 300) {
                            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                                message: "too many agent registration attempts; retry shortly".into(),
                            }));
                            break;
                        }

                        let now = Utc::now().timestamp();
                        if (now - timestamp).abs() > 300 {
                            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                                message: "clock skew too large".into(),
                            }));
                            break;
                        }

                        // Cryptographically bind device_id == ksl_<blake3(pubkey)[..16]>
                        match derive_device_id_from_pub_b64(&public_key_b64) {
                            Ok(expected_id) if expected_id == device_id => {}
                            _ => {
                                warn!(device_id = %device_id, "agent device_id does not match Ed25519 pubkey");
                                let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                                    message: "device_id does not match Ed25519 public key".into(),
                                }));
                                break;
                            }
                        }

                        let sign_msg = format!("{}|{}", device_id, timestamp);
                        if verify_ed25519_b64(&public_key_b64, sign_msg.as_bytes(), &signature_b64)
                            .is_err()
                        {
                            warn!(device_id = %device_id, "agent failed Ed25519 identity proof");
                            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                                message: "invalid Ed25519 identity signature".into(),
                            }));
                            break;
                        }

                        // Protect existing live QuickOneTime or Permanent device slots from key spoofing
                        if let Some(live_existing) = state.agents.get(&device_id) {
                            if live_existing.public_key_b64 != public_key_b64 {
                                let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                                    message: "active device_id public key mismatch".into(),
                                }));
                                break;
                            }
                        }

                        let mut authorized = false;
                        if let Ok(Some(existing)) = state.db.get_device(&device_id) {
                            if existing.public_key_b64 == public_key_b64 {
                                authorized = true;
                            } else {
                                let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                                    message: "device_id public key mismatch (possible spoofing)"
                                        .into(),
                                }));
                                break;
                            }
                        }
                        if !authorized {
                            let current_enroll = state.current_enroll_token();
                            if let Some(ref tok) = enroll_token {
                                if constant_time_str_eq(tok, &current_enroll) {
                                    authorized = true;
                                } else if let Ok(Some(link)) = state.db.get_support_link(tok) {
                                    if let Ok(exp) =
                                        chrono::DateTime::parse_from_rfc3339(&link.expires_at)
                                    {
                                        if exp.with_timezone(&Utc) > Utc::now() {
                                            if access_mode == AccessMode::Permanent
                                                && !link.allow_permanent
                                            {
                                                let _ = tx.try_send(OutgoingWs::signal(
                                                    SignalMessage::Error {
                                                        message: "support link does not allow permanent enrollment".into(),
                                                    },
                                                ));
                                                break;
                                            }
                                            let one_time = !link.allow_permanent;
                                            if state
                                                .db
                                                .consume_support_link_use(tok, one_time)
                                                .unwrap_or(false)
                                            {
                                                authorized = true;
                                            } else {
                                                let _ = tx.try_send(OutgoingWs::signal(
                                                    SignalMessage::Error {
                                                        message: "one-time support link already used".into(),
                                                    },
                                                ));
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if !authorized {
                            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                                message: "unauthorized agent: invalid enrollment or support token"
                                    .into(),
                            }));
                            break;
                        }

                        let pairing_blind = matches!(
                            pairing_code.as_deref(),
                            Some("blind") | Some("host-verified")
                        );
                        let clean_code = if pairing_blind {
                            None
                        } else {
                            pairing_code.and_then(|c| {
                                let d: String = c.chars().filter(|ch| ch.is_ascii_digit()).collect();
                                if d.len() == 6 { Some(d) } else { None }
                            })
                        };
                        let pairing_expires_at = if pairing_blind || clean_code.is_some() {
                            Some(Utc::now() + Duration::minutes(10))
                        } else {
                            None
                        };

                        let clean_name = sanitize_str(name, 120);
                        let clean_os_ver = sanitize_str(os_version, 120);
                        let clean_arch = sanitize_str(arch, 32);

                        let agent = ConnectedAgent {
                            conn_id,
                            device_id: device_id.clone(),
                            name: clean_name.clone(),
                            os,
                            os_version: clean_os_ver,
                            arch: clean_arch,
                            public_key_b64,
                            access_mode,
                            capabilities,
                            pairing_code: clean_code,
                            pairing_blind,
                            pairing_attempts: 0,
                            pairing_expires_at,
                            telemetry: None,
                            latency_ms: None,
                            remote_ip: remote_ip.clone(),
                            tx: tx.clone(),
                            last_persisted: std::time::Instant::now(),
                        };
                        let was_already_online = state.agents.contains_key(&device_id);
                        state.persist_connected_agent(&agent);
                        state.agents.insert(device_id.clone(), agent);
                        registered_device_id = Some(device_id.clone());
                        // Release pre-auth concurrency slot now that AgentHello is authenticated.
                        unauth_permit.take();
                        last_activity = std::time::Instant::now();

                        let _ = state.db.append_audit(
                            &clean_name,
                            "agent_connected",
                            Some(&device_id),
                            Some(&remote_ip),
                            &format!("mode={:?}", access_mode),
                        );
                        info!(device_id = %device_id, name = %clean_name, "agent connected");
                        if access_mode == AccessMode::Permanent {
                            crate::rmm_engine::spawn_drain_offline_jobs(
                                Arc::clone(&state),
                                device_id.clone(),
                            );
                        }
                        if access_mode == AccessMode::Permanent && !was_already_online {
                            notify_webhook(
                                Arc::clone(&state.db),
                                "agent_online",
                                format!("Device Online: {}", clean_name),
                                format!("{} ({:?}) connected from {}", clean_name, os, remote_ip),
                            );
                        }

                        let _ = tx.try_send(OutgoingWs::signal(SignalMessage::AgentRegistered {
                            device_id,
                            server_time: Utc::now().timestamp(),
                        }));
                    }

                    SignalMessage::AgentHeartbeat {
                        device_id,
                        telemetry,
                        capabilities,
                    } => {
                        let Some(ref my_dev_id) = registered_device_id else {
                            break;
                        };
                        if device_id != *my_dev_id {
                            warn!(claimed = %device_id, owner = %my_dev_id, "blocked cross-device heartbeat spoof");
                            break;
                        }
                        if let Some(mut entry) = state.agents.get_mut(my_dev_id) {
                            if entry.conn_id != conn_id {
                                // A newer connection for this device has already taken over.
                                break;
                            }
                            let clean_tel = sanitize_telemetry(telemetry);
                            let macs_changed = entry
                                .telemetry
                                .as_ref()
                                .map(|old| old.mac_addresses != clean_tel.mac_addresses)
                                .unwrap_or(!clean_tel.mac_addresses.is_empty());
                            let caps_changed = entry.capabilities != capabilities;
                            let should_persist = macs_changed
                                || caps_changed
                                || entry.last_persisted.elapsed()
                                    >= std::time::Duration::from_secs(300);
                            entry.telemetry = Some(clean_tel);
                            entry.capabilities = capabilities;
                            let snapshot = if should_persist {
                                entry.last_persisted = std::time::Instant::now();
                                Some(entry.clone())
                            } else {
                                None
                            };
                            drop(entry);
                            if let Some(snap) = snapshot {
                                state.persist_connected_agent(&snap);
                            }
                        } else {
                            // Server slot was cleared (e.g. device revoked); close so agent re-registers cleanly.
                            break;
                        }
                    }

                    SignalMessage::SessionAccept { ref session_id, .. }
                    | SignalMessage::SessionReject { ref session_id, .. }
                    | SignalMessage::RelayCiphertext { ref session_id, .. }
                    | SignalMessage::SessionClose { ref session_id, .. }
                    | SignalMessage::RtcOffer { ref session_id, .. }
                    | SignalMessage::RtcAnswer { ref session_id, .. }
                    | SignalMessage::RtcIceCandidate { ref session_id, .. } => {
                        let Some(ref my_dev_id) = registered_device_id else {
                            break;
                        };
                        let sid = session_id.clone();
                        let forward = state.sessions.get(&sid).and_then(|sess| {
                            if sess.device_id != *my_dev_id || sess.agent_conn_id != conn_id {
                                return None;
                            }
                            if matches!(msg, SignalMessage::RelayCiphertext { .. }) {
                                sess.frames_relayed.fetch_add(1, Ordering::Relaxed);
                            }
                            Some((
                                sess.client_tx.clone(),
                                sess.client_media_tx.clone(),
                                Arc::clone(&sess.media_dropped),
                            ))
                        });

                        if let Some((client_tx, client_media_tx, media_dropped)) = forward {
                            if matches!(msg, SignalMessage::SessionAccept { .. }) {
                                if let Some(mut ag) = state.agents.get_mut(my_dev_id) {
                                    ag.pairing_blind = false;
                                    ag.pairing_code = None;
                                }
                            }
                            let is_terminal = matches!(
                                msg,
                                SignalMessage::SessionReject { .. }
                                    | SignalMessage::SessionClose { .. }
                            );
                            let is_lossy_media = matches!(
                                msg,
                                SignalMessage::RelayCiphertext { channel, .. }
                                    if channel == kestrel_proto::ChannelId::Video as u8
                                        || channel == kestrel_proto::ChannelId::Audio as u8
                            );
                            let send_closed = if is_lossy_media {
                                match client_media_tx.try_send(OutgoingWs::signal(msg)) {
                                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => true,
                                    Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                        media_dropped.fetch_add(1, Ordering::Relaxed);
                                        false
                                    }
                                    Ok(()) => false,
                                }
                            } else {
                                // Reliable channels (Files, Clipboard, Input, Control, Shell, Chat, Cursor, Plugin)
                                // MUST propagate backpressure instead of silently dropping chunks/keyups!
                                let res = tokio::time::timeout(
                                    std::time::Duration::from_secs(5),
                                    client_tx.send(OutgoingWs::signal(msg)),
                                )
                                .await;
                                matches!(res, Ok(Err(_)))
                            };
                            if is_terminal || send_closed {
                                state.sessions.remove_if(&sid, |_, s| s.agent_conn_id == conn_id);
                                if send_closed && !is_terminal {
                                    let _ = tx.try_send(OutgoingWs::signal(
                                        SignalMessage::SessionClose {
                                            session_id: sid,
                                            reason: "controller disconnected".into(),
                                        },
                                    ));
                                }
                            }
                        }
                    }

                    SignalMessage::RmmResponse {
                        request_id,
                        ok,
                        payload_json,
                        error,
                    } => {
                        if let Some(ref my_dev_id) = registered_device_id {
                            if let Some((_, pending)) = state
                                .pending_rmm
                                .remove_if(&request_id, |_, e| e.device_id == *my_dev_id)
                            {
                                let _ = pending.reply_tx.send(RmmReply {
                                    ok,
                                    payload_json,
                                    error,
                                });
                            }
                        }
                    }

                    SignalMessage::Ping { nonce } => {
                        let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Pong { nonce }));
                    }

                    _ => {}
                }
            }
        }
    }

    if let Some(dev_id) = registered_device_id {
        // Always tear down every session bound specifically to THIS socket (`agent_conn_id == conn_id`)
        // so superseded sockets never leave orphan frozen sessions behind!
        let my_sessions: Vec<String> = state
            .sessions
            .iter()
            .filter(|e| e.value().agent_conn_id == conn_id)
            .map(|e| e.key().clone())
            .collect();
        for sid in my_sessions {
            if let Some((_, sess)) = state
                .sessions
                .remove_if(&sid, |_, s| s.agent_conn_id == conn_id)
            {
                let _ = sess.client_tx.try_send(OutgoingWs::signal(SignalMessage::SessionClose {
                    session_id: sid,
                    reason: "host agent disconnected".into(),
                }));
            }
        }

        // Fail-fast any in-flight RMM requests waiting on THIS disconnected agent socket
        // instead of hanging HTTP callers until the 300s timeout.
        state
            .pending_rmm
            .retain(|_, entry| entry.agent_conn_id != conn_id);

        // Only mark the device offline if this socket is STILL the active connection.
        if let Some((_, removed_agent)) = state
            .agents
            .remove_if(&dev_id, |_, a| a.conn_id == conn_id)
        {
            state.persist_connected_agent(&removed_agent);
            let _ = state.db.append_audit(
                &removed_agent.name,
                "agent_disconnected",
                Some(&dev_id),
                Some(&remote_ip),
                "socket closed",
            );
            info!(device_id = %dev_id, conn_id, "agent disconnected");
            if removed_agent.access_mode == AccessMode::Permanent {
                notify_webhook(
                    Arc::clone(&state.db),
                    "agent_offline",
                    format!("Device Offline: {}", removed_agent.name),
                    format!("{} disconnected (last IP {})", removed_agent.name, remote_ip),
                );
            }
        } else {
            info!(device_id = %dev_id, conn_id, "superseded agent socket closed (newer connection stays online)");
        }
    }

    drop(tx);
    let _ = tokio::time::timeout(std::time::Duration::from_millis(250), &mut writer).await;
    writer.abort();
}

pub struct ClientWsAuth {
    pub username: String,
    pub role: kestrel_proto::UserRole,
    pub allowed_groups: Vec<String>,
    pub remote_ip: String,
    pub revoked_rx: Option<watch::Receiver<bool>>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Handle authenticated WebSocket connection from a Web / Android Controller.
pub async fn handle_client_ws(socket: WebSocket, state: Arc<AppState>, auth: ClientWsAuth) {
    let ClientWsAuth {
        username,
        role,
        allowed_groups,
        remote_ip,
        mut revoked_rx,
        expires_at,
    } = auth;
    let client_conn_id = NEXT_CLIENT_CONN_ID.fetch_add(1, Ordering::Relaxed);
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut rx) = mpsc::channel::<OutgoingWs>(WS_QUEUE_CAPACITY);
    let (media_tx, mut media_rx) = mpsc::channel::<OutgoingWs>(WS_MEDIA_QUEUE_CAPACITY);

    let mut writer = tokio::spawn(async move {
        let mut batch = Vec::with_capacity(8);
        loop {
            batch.clear();
            // Always prioritize reliable control/input/cursor/file/shell frames over lossy media!
            let first = tokio::select! {
                biased;
                msg = rx.recv() => match msg {
                    Some(m) => m,
                    None => break,
                },
                media = media_rx.recv() => match media {
                    Some(m) => m,
                    None => break,
                },
            };
            batch.push(first);
            while batch.len() < 8 {
                if let Ok(next) = rx.try_recv() {
                    batch.push(next);
                } else if let Ok(next) = media_rx.try_recv() {
                    batch.push(next);
                } else {
                    break;
                }
            }
            let mut write_failed = false;
            for out in batch.drain(..) {
                let res = match out {
                    OutgoingWs::Signal(msg) => match serde_json::to_string(&msg) {
                        Ok(text) => ws_tx.feed(Message::Text(text.into())).await,
                        Err(_) => continue,
                    },
                    OutgoingWs::Binary(bin) => ws_tx.feed(Message::Binary(bin)).await,
                    OutgoingWs::Ping(payload) => ws_tx.feed(Message::Ping(payload)).await,
                };
                if res.is_err() {
                    write_failed = true;
                    break;
                }
            }
            if write_failed || ws_tx.flush().await.is_err() {
                break;
            }
        }
    });

    let mut owned_sessions: HashSet<String> = HashSet::new();
    let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(30));
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_activity = std::time::Instant::now();

    let expiry_sleep = async {
        match expires_at {
            Some(exp) => {
                let rem = (exp - Utc::now()).to_std().unwrap_or_default();
                tokio::time::sleep(rem).await;
            }
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(expiry_sleep);

    loop {
        let maybe_frame = tokio::select! {
            _ = &mut writer => {
                break;
            }
            _ = keepalive.tick() => {
                if last_activity.elapsed() > std::time::Duration::from_secs(90) {
                    tracing::warn!(
                        user = %username,
                        client_conn_id,
                        "evicting unresponsive/half-open client WebSocket after 90s idle"
                    );
                    break;
                }
                owned_sessions.retain(|sid| {
                    state
                        .sessions
                        .get(sid)
                        .map(|s| s.client_conn_id == client_conn_id)
                        .unwrap_or(false)
                });
                if matches!(
                    tx.try_send(OutgoingWs::Ping(axum::body::Bytes::from_static(b"ksl"))),
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_))
                ) {
                    break;
                }
                continue;
            }
            _ = &mut expiry_sleep => {
                let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                    message: "auth session expired".into(),
                }));
                break;
            }
            _ = async {
                match revoked_rx.as_mut() {
                    Some(rx) => {
                        if *rx.borrow() {
                            return;
                        }
                        let _ = rx.changed().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => {
                if revoked_rx.as_ref().map(|r| *r.borrow()).unwrap_or(false) {
                    let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
                        message: "auth session revoked".into(),
                    }));
                    break;
                }
                continue;
            }
            frame = ws_rx.next() => frame,
        };

        let Some(Ok(frame)) = maybe_frame else {
            break;
        };
        last_activity = std::time::Instant::now();

        match frame {
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Binary(bytes) => {
                if let Some(sid) = extract_binary_session_id(&bytes) {
                    if owned_sessions.contains(sid) {
                        let dead_sid = match state.sessions.get(sid) {
                            Some(sess) if sess.client_conn_id == client_conn_id => {
                                sess.frames_relayed.fetch_add(1, Ordering::Relaxed);
                                let key = sess.key();
                                match sess.agent_tx.try_send(OutgoingWs::Binary(bytes)) {
                                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                                        Some((key.clone(), true))
                                    }
                                    _ => None,
                                }
                            }
                            _ => Some((sid.to_owned(), false)),
                        };
                        if let Some((dead, notify_client)) = dead_sid {
                            owned_sessions.remove(&dead);
                            if notify_client {
                                state
                                    .sessions
                                    .remove_if(&dead, |_, s| s.client_conn_id == client_conn_id);
                                let _ = tx.try_send(OutgoingWs::signal(
                                    SignalMessage::SessionClose {
                                        session_id: dead,
                                        reason: "host agent disconnected".into(),
                                    },
                                ));
                            }
                        }
                    }
                }
                continue;
            }
            Message::Close(_) => break,
            Message::Text(t) => {
                let Ok(msg) = serde_json::from_str::<SignalMessage>(t.as_str()) else {
                    let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Error {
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
                        if !is_valid_session_id(&session_id) {
                            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                session_id,
                                reason: "invalid session_id format".into(),
                            }));
                            continue;
                        }

                        // Enforce group-based RBAC access before allowing session handshake
                        if role != kestrel_proto::UserRole::Admin && !allowed_groups.is_empty() {
                            let meta = state.load_all_device_meta();
                            let dev_group = meta
                                .get(&target_device_id)
                                .map(|m| m.group.as_str())
                                .unwrap_or("");
                            let group_ok = allowed_groups
                                .iter()
                                .any(|g| g.eq_ignore_ascii_case(dev_group.trim()));
                            if !group_ok {
                                let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                    session_id,
                                    reason: "forbidden: device outside user's allowed groups".into(),
                                }));
                                continue;
                            }
                        }

                        // Viewer role is strictly clamped to view-only screen inspection
                        let requested_caps = if role == kestrel_proto::UserRole::Viewer {
                            kestrel_proto::Capabilities {
                                view_screen: requested_caps.view_screen,
                                input_control: false,
                                clipboard: false,
                                file_transfer: false,
                                shell: false,
                                audio: requested_caps.audio,
                                privacy_curtain: false,
                                annotation: false,
                            }
                        } else {
                            requested_caps
                        };

                        // Reject duplicate session_id BEFORE checking/consuming single-use pairing code!
                        if state.sessions.contains_key(&session_id) {
                            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                session_id,
                                reason: "session_id already in use".into(),
                            }));
                            continue;
                        }

                        let require_6digit_qs = state
                            .db
                            .get_setting("fleet_policies")
                            .ok()
                            .flatten()
                            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                            .and_then(|v| v.get("require_6digit_for_quick_support").and_then(|b| b.as_bool()))
                            .unwrap_or(true);

                        // Atomically verify online status + pairing code (constant-time, 5-attempt lockout, 10m TTL, single-use)
                        let (agent_conn_id, agent_name, agent_tx) = {
                            let Some(mut agent) = state.agents.get_mut(&target_device_id) else {
                                let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                    session_id,
                                    reason: "target device is offline".into(),
                                }));
                                continue;
                            };

                            if agent.access_mode == AccessMode::QuickOneTime
                                && require_6digit_qs
                                && agent.pairing_code.is_none()
                                && !agent.pairing_blind
                            {
                                let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                    session_id,
                                    reason: "Quick Support pairing code expired or already used".into(),
                                }));
                                continue;
                            }

                            if agent.pairing_blind {
                                if agent
                                    .pairing_expires_at
                                    .map(|e| Utc::now() > e)
                                    .unwrap_or(false)
                                {
                                    agent.pairing_blind = false;
                                    let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                        session_id,
                                        reason: "Quick Support 6-digit pairing code has expired".into(),
                                    }));
                                    continue;
                                }
                                if agent.pairing_attempts >= 5 {
                                    agent.pairing_blind = false;
                                    let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                        session_id,
                                        reason: "too many invalid pairing attempts; code locked".into(),
                                    }));
                                    continue;
                                }
                                // Blind-relay verification: host agent validates the pairing proof
                                // end-to-end; relay counts attempts (max 5) to bound forwarding.
                                agent.pairing_attempts = agent.pairing_attempts.saturating_add(1);
                            } else if let Some(ref expected_code) = agent.pairing_code.clone() {
                                if agent
                                    .pairing_expires_at
                                    .map(|e| Utc::now() > e)
                                    .unwrap_or(false)
                                {
                                    agent.pairing_code = None;
                                    let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                        session_id,
                                        reason: "Quick Support 6-digit pairing code has expired".into(),
                                    }));
                                    continue;
                                }
                                let provided_raw = pairing_code.as_deref().unwrap_or("").trim();
                                let matched = if let Some(proof_hex) = provided_raw.strip_prefix("v2:") {
                                    let expected_proof = blake3::hash(
                                        format!(
                                            "kestrel-pair-v2|{}|{}|{}|{}",
                                            session_id,
                                            target_device_id,
                                            client_eph_pub_b64,
                                            expected_code
                                        )
                                        .as_bytes(),
                                    )
                                    .to_hex()
                                    .to_string();
                                    constant_time_str_eq(proof_hex, &expected_proof)
                                } else {
                                    let provided = provided_raw.replace([' ', '-'], "");
                                    constant_time_str_eq(&provided, expected_code)
                                };
                                if !matched {
                                    agent.pairing_attempts = agent.pairing_attempts.saturating_add(1);
                                    let reason = if agent.pairing_attempts >= 5 {
                                        agent.pairing_code = None;
                                        "too many invalid pairing attempts; code locked"
                                    } else {
                                        "invalid 6-digit Quick Support pairing code"
                                    };
                                    let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                        session_id,
                                        reason: reason.into(),
                                    }));
                                    continue;
                                }
                                // Single-use: consume pairing code on match
                                agent.pairing_code = None;
                            }
                            (agent.conn_id, agent.name.clone(), agent.tx.clone())
                        };

                        let active = ActiveSession {
                            device_id: target_device_id.clone(),
                            agent_conn_id,
                            client_conn_id,
                            agent_tx: agent_tx.clone(),
                            client_tx: tx.clone(),
                            client_media_tx: media_tx.clone(),
                            frames_relayed: Arc::new(AtomicU64::new(0)),
                            media_dropped: Arc::new(AtomicU64::new(0)),
                        };
                        match state.sessions.entry(session_id.clone()) {
                            Entry::Occupied(_) => {
                                let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                    session_id,
                                    reason: "session_id already in use".into(),
                                }));
                                continue;
                            }
                            Entry::Vacant(v) => {
                                v.insert(active);
                            }
                        }
                        owned_sessions.insert(session_id.clone());

                        let _ = state.db.append_audit(
                            &username,
                            "session_started",
                            Some(&target_device_id),
                            Some(&remote_ip),
                            &format!("session_id={} (blind E2EE)", session_id),
                        );
                        notify_webhook(
                            Arc::clone(&state.db),
                            "session_started",
                            format!("Remote Session Started: {}", agent_name),
                            format!("{} connected to {} from {}", username, agent_name, remote_ip),
                        );

                        let send_res = tokio::time::timeout(
                            std::time::Duration::from_secs(3),
                            agent_tx.send(OutgoingWs::signal(SignalMessage::SessionRequest {
                                session_id: session_id.clone(),
                                target_device_id,
                                controller_name: if controller_name.is_empty() {
                                    username.clone()
                                } else {
                                    sanitize_str(controller_name, 80)
                                },
                                client_eph_pub_b64,
                                requested_caps,
                                pairing_code,
                            })),
                        )
                        .await;
                        if !matches!(send_res, Ok(Ok(()))) {
                            state.sessions.remove(&session_id);
                            owned_sessions.remove(&session_id);
                            let _ = tx.try_send(OutgoingWs::signal(SignalMessage::SessionReject {
                                session_id,
                                reason: "host agent did not respond to session request".into(),
                            }));
                        }
                    }

                    SignalMessage::RelayCiphertext {
                        ref session_id,
                        channel,
                        ..
                    } => {
                        let sid = session_id.clone();
                        if owned_sessions.contains(&sid) {
                            let target_tx = state.sessions.get(&sid).and_then(|sess| {
                                if sess.client_conn_id == client_conn_id {
                                    sess.frames_relayed.fetch_add(1, Ordering::Relaxed);
                                    Some(sess.agent_tx.clone())
                                } else {
                                    None
                                }
                            });
                            let dead = if let Some(agent_tx) = target_tx {
                                if channel == kestrel_proto::ChannelId::Video as u8
                                    || channel == kestrel_proto::ChannelId::Audio as u8
                                {
                                    matches!(
                                        agent_tx.try_send(OutgoingWs::signal(msg)),
                                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_))
                                    )
                                } else {
                                    let res = tokio::time::timeout(
                                        std::time::Duration::from_secs(5),
                                        agent_tx.send(OutgoingWs::signal(msg)),
                                    )
                                    .await;
                                    matches!(res, Ok(Err(_)))
                                }
                            } else {
                                true
                            };
                            if dead {
                                owned_sessions.remove(&sid);
                                if state
                                    .sessions
                                    .remove_if(&sid, |_, s| s.client_conn_id == client_conn_id)
                                    .is_some()
                                {
                                    let _ = tx.try_send(OutgoingWs::signal(
                                        SignalMessage::SessionClose {
                                            session_id: sid,
                                            reason: "host agent disconnected".into(),
                                        },
                                    ));
                                }
                            }
                        }
                    }

                    SignalMessage::SessionClose {
                        ref session_id,
                        ref reason,
                    } => {
                        if owned_sessions.remove(session_id) {
                            if let Some((_, sess)) = state
                                .sessions
                                .remove_if(session_id, |_, s| s.client_conn_id == client_conn_id)
                            {
                                let _ = sess.agent_tx.try_send(OutgoingWs::signal(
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
                    }

                    SignalMessage::RtcOffer { ref session_id, .. }
                    | SignalMessage::RtcAnswer { ref session_id, .. }
                    | SignalMessage::RtcIceCandidate { ref session_id, .. } => {
                        let sid = session_id.clone();
                        if owned_sessions.contains(&sid) {
                            let target_tx = state.sessions.get(&sid).and_then(|sess| {
                                if sess.client_conn_id == client_conn_id {
                                    Some(sess.agent_tx.clone())
                                } else {
                                    None
                                }
                            });
                            if let Some(agent_tx) = target_tx {
                                let _ = agent_tx.try_send(OutgoingWs::signal(msg));
                            }
                        }
                    }

                    SignalMessage::Ping { nonce } => {
                        let _ = tx.try_send(OutgoingWs::signal(SignalMessage::Pong { nonce }));
                    }

                    _ => {}
                }
            }
        }
    }

    for sid in owned_sessions {
        if let Some((_, sess)) = state
            .sessions
            .remove_if(&sid, |_, s| s.client_conn_id == client_conn_id)
        {
            let _ = sess.agent_tx.try_send(OutgoingWs::signal(SignalMessage::SessionClose {
                session_id: sid,
                reason: "controller disconnected".into(),
            }));
        }
    }

    drop(tx);
    drop(media_tx);
    let _ = tokio::time::timeout(std::time::Duration::from_millis(250), &mut writer).await;
    writer.abort();
}
