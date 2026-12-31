//! Global SQLite Durable Object hub.
//!
//! All durable state lives in the DO's SQLite database. WebSocket handlers are hibernatable:
//! each socket stores only a tiny `WsAttachment` (user id/email), while permissions, room
//! membership, rate limits and sequence numbers are derived from SQLite / meta as needed.

use crate::db::{self, Db};
use crate::http::{self, AppError};
use crate::quota;
use crate::util;
use blakevoicex_protocol::{
    encode_gateway_frame, GatewayFrame, Presence, PresenceStatus, QuotaLimits, ServerEvent,
    ServiceKind, TransportMode, TransportPath,
};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use worker::{
    console_warn, durable_object, DurableObject, Env, Request, Response, State, WebSocket,
    WebSocketIncomingMessage, WebSocketPair,
};

/// Attachment serialized onto each hibernatable WebSocket. Only identity lives here; every
/// authorization decision is re-evaluated against SQLite at fan-out time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WsAttachment {
    pub user_id: String,
    #[serde(default)]
    pub email: Option<String>,
}

#[durable_object(websocket)]
pub struct Hub {
    pub(crate) state: State,
    pub(crate) env: Env,
    rate: RefCell<HashMap<String, Vec<i64>>>,
}

impl Hub {
    pub fn db(&self) -> Db {
        Db::new(self.state.storage().sql())
    }

    fn new_inner(state: State, env: Env) -> Self {
        let sql = state.storage().sql();
        // Starts the blocking initialization future immediately; events are held until it
        // completes. Never awaited here because DurableObject::new is synchronous.
        let _init = state.block_concurrency_while(async move { db::bootstrap(&sql) });
        Self {
            state,
            env,
            rate: RefCell::new(HashMap::new()),
        }
    }

    // ---- rate limiting (in-memory, resets on hibernation) -----------------

    /// Sliding-window rate limiter keyed per user + action. Returns `RateLimited` when the
    /// caller has already used `limit` events in the trailing `window_ms`.
    pub fn check_rate(&self, key: &str, limit: usize, window_ms: i64) -> Result<(), AppError> {
        let now = util::now_ms();
        let cutoff = now.saturating_sub(window_ms);
        let mut map = self.rate.borrow_mut();
        let bucket = map.entry(key.to_owned()).or_default();
        bucket.retain(|t| *t > cutoff);
        if bucket.len() >= limit {
            return Err(AppError::rate_limited(format!(
                "rate limit exceeded; retry in {} seconds",
                (bucket[0] + window_ms - now).max(1) / 1000
            )));
        }
        bucket.push(now);
        // Prevent unbounded growth from many one-off user ids.
        if map.len() > 1024 {
            map.retain(|_, entries| entries.last().copied().unwrap_or(0) > cutoff);
        }
        Ok(())
    }

    // ---- usage / quota ----------------------------------------------------

    /// Count one authenticated API request in the daily usage row.
    pub fn account_request(&self, db: &Db) -> Result<(), AppError> {
        let now = util::now_ms();
        let today = quota::utc_date(now);
        db.usage_add_request(&today)?;
        db.set_meta("usage_day", &today)?;
        Ok(())
    }

    /// Count a number of extra modifying statements (used for multi-statement operations
    /// whose individual statements are bookkeeping rather than `Db::execute` calls).
    pub fn account_extra_writes(&self, db: &Db, writes: u64) -> Result<(), AppError> {
        if writes > 0 {
            let today = quota::utc_date(util::now_ms());
            db.usage_add_writes(&today, writes)?;
        }
        Ok(())
    }

    /// Count voice participant-seconds for the current UTC day.
    pub fn account_voice_seconds(&self, db: &Db, seconds: u64) -> Result<(), AppError> {
        if seconds > 0 {
            let today = quota::utc_date(util::now_ms());
            db.usage_add_voice_seconds(&today, seconds)?;
        }
        Ok(())
    }

    /// Count downloaded attachment/LiveKit bytes for the current UTC day.
    pub fn account_download_bytes(&self, db: &Db, bytes: u64) -> Result<(), AppError> {
        if bytes > 0 {
            let today = quota::utc_date(util::now_ms());
            db.usage_add_download_bytes(&today, bytes)?;
        }
        Ok(())
    }

    /// Re-evaluate usage thresholds and rollovers. Persists transport modes in meta and
    /// broadcasts a `TransportMode` event for each mode that changed.
    pub fn evaluate_quota(&self, db: &Db) -> Result<(), AppError> {
        let now = util::now_ms();
        let today = quota::utc_date(now);
        let month = quota::utc_month(now);
        db.set_meta("usage_day", &today)?;
        db.set_meta("usage_month", &month)?;
        let today_record = db
            .usage_row(&today)?
            .unwrap_or(blakevoicex_protocol::UsageRecord {
                date: today.clone(),
                requests: 0,
                writes: 0,
                voice_seconds: 0,
                download_bytes: 0,
            });
        let month_rows = db.usage_month_rows(&month)?;
        let totals = quota::monthly_totals(&month_rows, &month);
        let limits = QuotaLimits::default();
        let evaluation = quota::evaluate_usage(
            &today_record,
            totals.voice_seconds,
            totals.download_bytes,
            &limits,
        );

        let stored = db.get_meta("transport_modes")?;
        let mut modes = db::transport_modes_from_json(stored.as_deref());
        let mut changed: Vec<TransportMode> = Vec::new();
        for service in [ServiceKind::Text, ServiceKind::Voice] {
            let idx = modes
                .iter()
                .position(|m| m.service == service)
                .unwrap_or_else(|| {
                    modes.push(TransportMode::cloud(service));
                    modes.len() - 1
                });
            let current = modes[idx].clone();
            let mut next = current.clone();

            // Automatic rollover: a backup mode whose `until` has elapsed returns to Cloud.
            if current.path == TransportPath::P2p {
                if let Some(until) = current.until {
                    if now >= until {
                        next = quota::restored_cloud_mode(service);
                    }
                }
            }

            let (threshold_hit, detail) = match service {
                ServiceKind::Text => (evaluation.text_switch, evaluation.text_detail.clone()),
                ServiceKind::Voice => (evaluation.voice_switch, evaluation.voice_detail.clone()),
            };
            // Crossing the threshold switches to P2P. If a rollover just restored Cloud but
            // usage is still above threshold (unexpected edge), re-arm P2P for the new window.
            if threshold_hit && next.path == TransportPath::Cloud {
                next = quota::p2p_mode(service, now, detail);
            }

            if next != current {
                modes[idx] = next.clone();
                changed.push(next);
            }
        }

        // Ensure both services are always present in the persisted list.
        modes = quota::normalize_transport_modes(modes);
        if !changed.is_empty() {
            db.set_meta("transport_modes", &db::transport_modes_to_json(&modes))?;
            for mode in changed {
                self.broadcast_logged(db, ServerEvent::TransportMode { mode }, |_| true)
                    .map_err(|e| {
                        console_warn!("failed to broadcast transport mode: {:?}", e);
                        e
                    })
                    .ok();
            }
        }
        Ok(())
    }

    // ---- gateway fan-out --------------------------------------------------

    pub fn fanout<F>(&self, bytes: &[u8], include: &F)
    where
        F: Fn(&WsAttachment) -> bool,
    {
        for ws in self.state.get_websockets() {
            let Ok(Some(att)) = ws.deserialize_attachment::<WsAttachment>() else {
                continue;
            };
            if !include(&att) {
                continue;
            }
            if let Err(err) = ws.send_with_bytes(bytes) {
                console_warn!("websocket send failed: {err:?}");
            }
        }
    }

    /// Encode and broadcast an ephemeral (unlogged, `seq = 0`) event.
    pub fn send_ephemeral<F>(&self, event: ServerEvent, include: F) -> Result<(), AppError>
    where
        F: Fn(&WsAttachment) -> bool,
    {
        let frame = GatewayFrame::typed(0, event);
        let bytes = encode_gateway_frame(&frame)
            .map_err(|e| AppError::internal(format!("failed to encode gateway frame: {e}")))?;
        self.fanout(&bytes, &include);
        Ok(())
    }

    /// Send an ephemeral event to a single socket.
    pub fn send_ephemeral_to(&self, ws: &WebSocket, event: ServerEvent) {
        let frame = GatewayFrame::typed(0, event);
        match encode_gateway_frame(&frame) {
            Ok(bytes) => {
                if let Err(err) = ws.send_with_bytes(&bytes) {
                    console_warn!("websocket direct send failed: {err:?}");
                }
            }
            Err(err) => console_warn!("failed to encode direct gateway frame: {err}"),
        }
    }

    /// Allocate a monotonic sequence, append the frame to the replay log, and fan it out to
    /// sockets accepted by `include`.
    pub fn broadcast_logged<F>(
        &self,
        db: &Db,
        event: ServerEvent,
        include: F,
    ) -> Result<(), AppError>
    where
        F: Fn(&WsAttachment) -> bool,
    {
        let seq = db.allocate_seq()?;
        let frame = GatewayFrame::typed(seq, event);
        let bytes = encode_gateway_frame(&frame)
            .map_err(|e| AppError::internal(format!("failed to encode gateway frame: {e}")))?;
        db.event_log_append(seq, &bytes, util::now_ms())?;
        self.fanout(&bytes, &include);
        Ok(())
    }

    /// Broadcast a channel-scoped event to current viewers (VIEW or DM membership), optionally
    /// skipping one user (used to exclude the typist from their own typing indicator).
    pub fn broadcast_channel_event(
        &self,
        db: &Db,
        channel_id: &str,
        event: ServerEvent,
        exclude_user: Option<&str>,
        logged: bool,
    ) -> Result<(), AppError> {
        let Some(channel) = db.channel_by_id(channel_id)? else {
            return Ok(());
        };
        let include = |att: &WsAttachment| -> bool {
            if exclude_user == Some(att.user_id.as_str()) {
                return false;
            }
            match db.channel_permissions(&channel, &att.user_id) {
                Ok(Some(perms)) => perms.contains(blakevoicex_protocol::Permissions::VIEW),
                _ => false,
            }
        };
        if logged {
            self.broadcast_logged(db, event, include)
        } else {
            self.send_ephemeral(event, include)
        }
    }

    /// Broadcast a presence change to every connected socket.
    pub fn broadcast_presence(&self, user_id: &str, status: PresenceStatus) {
        let presence = Presence {
            user_id: user_id.to_owned().into(),
            status,
            last_seen_at: if status == PresenceStatus::Offline {
                Some(util::now_ms())
            } else {
                None
            },
        };
        let _ = self.send_ephemeral(ServerEvent::Presence { presence }, |_| true);
    }

    fn on_socket_gone(&self, ws: &WebSocket) {
        let Ok(Some(att)) = ws.deserialize_attachment::<WsAttachment>() else {
            return;
        };
        let other_open = self.state.get_websockets().into_iter().any(|other| {
            if &other == ws {
                return false;
            }
            other
                .deserialize_attachment::<WsAttachment>()
                .ok()
                .flatten()
                .map(|a| a.user_id == att.user_id)
                .unwrap_or(false)
        });
        if !other_open {
            self.broadcast_presence(&att.user_id, PresenceStatus::Offline);
        }
    }

    // ---- request entry ----------------------------------------------------

    pub async fn handle_request(&self, mut req: Request) -> Response {
        match crate::routes::handle(self, &mut req).await {
            Ok(resp) => resp,
            Err(err) => err.into_response(),
        }
    }

    /// Upgrade the current request to the gateway WebSocket. All errors are returned before
    /// the upgrade so clients receive normal JSON status codes.
    pub async fn handle_gateway(
        &self,
        req: &mut Request,
        auth: &crate::routes::Caller,
    ) -> Result<Response, AppError> {
        let db = self.db();
        let latest_seq = db.current_seq()?;

        // Determine replay/resync state before accepting anything.
        let mut replay_from: Option<u64> = None;
        let mut resync_reason: Option<String> = None;
        if let Some(since_raw) = http::query_param(req, "since") {
            let since = since_raw.trim().parse::<u64>().map_err(|_| {
                AppError::bad_request("query parameter `since` must be a non-negative integer")
            })?;
            if since > latest_seq {
                resync_reason = Some(format!(
                    "requested sequence {since} is ahead of hub sequence {latest_seq}"
                ));
            } else if since == latest_seq {
                replay_from = Some(since);
            } else {
                let frames = db.event_log_after(since)?;
                let expected = latest_seq - since;
                let contiguous = frames.len() as u64 == expected
                    && frames
                        .first()
                        .map(|(seq, _)| *seq == since + 1)
                        .unwrap_or(false)
                    && frames
                        .last()
                        .map(|(seq, _)| *seq == latest_seq)
                        .unwrap_or(false);
                if contiguous {
                    replay_from = Some(since);
                } else {
                    let oldest = db.event_log_min_seq()?;
                    resync_reason = Some(match oldest {
                        Some(min) => format!(
                            "requested sequence {since} is older than retained history (oldest retained: {min})"
                        ),
                        None => format!(
                            "requested sequence {since} is older than retained history"
                        ),
                    });
                }
            }
        }

        let upgrade_ok = http::header(req, "upgrade")
            .map(|v| v.eq_ignore_ascii_case("websocket"))
            .unwrap_or(false);
        if !upgrade_ok {
            return Err(AppError::bad_request(
                "GET /v1/gateway requires a WebSocket upgrade",
            ));
        }
        if self.state.get_websockets().len() >= blakevoicex_protocol::MAX_HUB_CONNECTIONS {
            return Err(AppError::rate_limited(
                "gateway connection limit reached; try again shortly",
            ));
        }

        // Build the fresh Ready frame before creating the pair so failures stay JSON.
        let snapshot = crate::routes::build_snapshot(self, &db, &auth.user_id)?;
        let session_id = util::new_ulid()?;
        let ready = blakevoicex_protocol::Ready {
            protocol_version: blakevoicex_protocol::PROTOCOL_VERSION,
            min_supported_version: blakevoicex_protocol::MIN_SUPPORTED_PROTOCOL_VERSION,
            session_id,
            snapshot,
            latest_seq,
            replay_from_seq: replay_from,
            server_time: util::now_ms(),
        };
        let ready_frame = GatewayFrame::ready(ready);
        let ready_bytes = encode_gateway_frame(&ready_frame)
            .map_err(|e| AppError::internal(format!("failed to encode Ready: {e}")))?;

        let pair = WebSocketPair::new()?;
        let client = pair.client;
        let server = pair.server;
        server.serialize_attachment(WsAttachment {
            user_id: auth.user_id.clone(),
            email: auth.email.clone(),
        })?;
        // Hibernation API: `accept_web_socket` accepts the server side on our behalf.
        // Do not call `server.accept()` here; that would opt into the non-hibernating API.
        self.state.accept_web_socket(&server);

        // Ready first, then replay frames or a resync instruction.
        if let Err(err) = server.send_with_bytes(&ready_bytes) {
            console_warn!("failed to send Ready frame: {err:?}");
        }
        if let Some(reason) = resync_reason {
            self.send_ephemeral_to(&server, ServerEvent::ResyncRequired { reason });
        } else if let Some(since) = replay_from {
            if since < latest_seq {
                match db.event_log_after(since) {
                    Ok(frames) => {
                        for (_, bytes) in frames {
                            if let Err(err) = server.send_with_bytes(&bytes) {
                                console_warn!("failed to send replay frame: {err:?}");
                                break;
                            }
                        }
                    }
                    Err(err) => {
                        console_warn!("failed to read event log for replay: {err:?}");
                        self.send_ephemeral_to(
                            &server,
                            ServerEvent::ResyncRequired {
                                reason: "server failed to read replay history".to_owned(),
                            },
                        );
                    }
                }
            }
        }

        // Presence is approximate and ephemeral.
        self.broadcast_presence(&auth.user_id, PresenceStatus::Online);

        Response::from_websocket(client).map_err(AppError::from)
    }
}

impl DurableObject for Hub {
    fn new(state: State, env: Env) -> Self {
        Self::new_inner(state, env)
    }

    async fn fetch(&self, req: Request) -> worker::Result<Response> {
        Ok(self.handle_request(req).await)
    }

    async fn websocket_message(
        &self,
        _ws: WebSocket,
        _message: WebSocketIncomingMessage,
    ) -> worker::Result<()> {
        // The gateway is server-push; client frames (including application heartbeats) are
        // intentionally ignored without closing the socket.
        Ok(())
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        code: usize,
        reason: String,
        was_clean: bool,
    ) -> worker::Result<()> {
        self.on_socket_gone(&ws);
        // Complete the closing handshake when the peer sent a sendable close code.
        if code >= 1000 && code < 5000 && !matches!(code, 1004 | 1005 | 1006 | 1015) {
            let _ = ws.close(Some(code as u16), Some(reason.as_str()));
        } else if was_clean {
            let _ = ws.close(None::<u16>, None::<&str>);
        }
        Ok(())
    }

    async fn websocket_error(&self, ws: WebSocket, error: worker::Error) -> worker::Result<()> {
        console_warn!("gateway websocket error: {error:?}");
        self.on_socket_gone(&ws);
        Ok(())
    }
}
