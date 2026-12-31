//! Network transport helpers: reconnect backoff, heartbeat tracking and the gateway
//! WebSocket task.

use crate::auth::FirebaseAuth;
use crate::core::CoreEvent;
use crate::error::CoreError;
use crate::util::{http_to_ws, now_ms};
use blakevoicex_protocol::{
    decode_gateway_frame, GatewayFrame, DEVICE_ID_HEADER, GATEWAY_HEARTBEAT_INTERVAL_SECS,
    GATEWAY_MAX_MISSED_HEARTBEATS, GATEWAY_MAX_RECONNECT_BACKOFF_SECS, PROTOCOL_VERSION,
    PROTOCOL_VERSION_HEADER,
};
use futures_util::{SinkExt, StreamExt};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Notify};
use tokio::time::MissedTickBehavior;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// Maximum reconnect delay (seconds) from the protocol constants.
pub const MAX_BACKOFF_SECS: u64 = GATEWAY_MAX_RECONNECT_BACKOFF_SECS;

/// Exponential backoff with jitter for reconnects and retries.
///
/// Delay for attempt `n` (0-based) is `min(cap, base * 2^n) * factor`, where `factor` is drawn
/// from `[0.75, 1.25]`, and the result is capped at `cap` (30 s by default). A successful
/// connection calls [`Backoff::reset`].
#[derive(Clone, Debug)]
pub struct Backoff {
    attempt: u32,
    base: Duration,
    cap: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

impl Backoff {
    /// Standard backoff: 1 s base, 30 s cap.
    pub fn new() -> Self {
        Self {
            attempt: 0,
            base: Duration::from_secs(1),
            cap: Duration::from_secs(MAX_BACKOFF_SECS),
        }
    }

    /// Custom base/cap (tests).
    pub fn with_limits(base: Duration, cap: Duration) -> Self {
        Self {
            attempt: 0,
            base,
            cap,
        }
    }

    /// Number of delays produced since the last reset.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// Reset after a successful connection.
    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    /// Delay for an explicit attempt index with an explicit jitter factor (1.0 = no jitter).
    pub fn delay_for(attempt: u32, factor: f64, base: Duration, cap: Duration) -> Duration {
        let exponent = attempt.min(31);
        let multiplier = 2f64.powi(exponent as i32);
        let base_secs = base.as_secs_f64();
        let cap_secs = cap.as_secs_f64();
        let factor = if factor.is_finite() && factor > 0.0 {
            factor
        } else {
            1.0
        };
        let secs = (base_secs * multiplier * factor).min(cap_secs);
        Duration::from_secs_f64(secs.max(0.0))
    }

    /// Next delay with the supplied jitter factor; advances the attempt counter.
    pub fn next_delay_with_factor(&mut self, factor: f64) -> Duration {
        let delay = Self::delay_for(self.attempt, factor, self.base, self.cap);
        self.attempt = self.attempt.saturating_add(1);
        delay
    }

    /// Next delay with random jitter in `[0.75, 1.25]`.
    pub fn next_delay(&mut self) -> Duration {
        let factor = 0.75 + rand::random::<f64>() * 0.5;
        self.next_delay_with_factor(factor)
    }
}

/// Action decided by the gateway heartbeat tracker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeartbeatAction {
    /// Send a Ping control frame and wait for inbound activity.
    SendPing,
    /// Two heartbeats were missed: drop the socket and reconnect.
    Drop,
}

/// Pure heartbeat state machine (tested without a socket).
#[derive(Clone, Debug)]
pub struct HeartbeatTracker {
    max_missed: u32,
    awaiting_pong: bool,
    missed: u32,
}

impl HeartbeatTracker {
    /// Create a tracker that drops after `max_missed` unanswered heartbeats.
    pub fn new(max_missed: u32) -> Self {
        Self {
            max_missed: max_missed.max(1),
            awaiting_pong: false,
            missed: 0,
        }
    }

    /// Called every heartbeat interval.
    pub fn on_tick(&mut self) -> HeartbeatAction {
        if self.awaiting_pong {
            self.missed = self.missed.saturating_add(1);
            if self.missed >= self.max_missed {
                return HeartbeatAction::Drop;
            }
        }
        self.awaiting_pong = true;
        HeartbeatAction::SendPing
    }

    /// Called on any inbound frame (Pong, Ping, Binary, Text): connection is alive.
    pub fn on_inbound(&mut self) {
        self.awaiting_pong = false;
        self.missed = 0;
    }

    /// Unanswered heartbeats so far.
    pub fn missed(&self) -> u32 {
        self.missed
    }
}

/// Build the gateway WebSocket URL from the Worker HTTP(S) base URL.
pub fn build_gateway_url(server_url: &str, since: u64) -> String {
    let base = http_to_ws(server_url);
    format!("{base}/v1/gateway?since={since}")
}

/// Everything the gateway task needs.
pub struct GatewayContext {
    /// Session generation (stale events are dropped by the core).
    pub generation: u64,
    /// Worker base URL (http/https).
    pub server_url: String,
    /// Registered device id sent as `X-Device-Id`.
    pub device_id: String,
    /// Firebase auth for ID tokens.
    pub auth: Arc<FirebaseAuth>,
    /// Shared last applied sequence number.
    pub last_seq: Arc<AtomicU64>,
    /// Events back to the core.
    pub events: mpsc::Sender<CoreEvent>,
    /// Wakes the gateway to reconnect immediately.
    pub kick: Arc<Notify>,
    /// Heartbeat interval override (seconds).
    pub heartbeat_secs: u64,
    /// Missed heartbeat limit override.
    pub max_missed: u32,
}

enum ConnectError {
    Unauthorized(String),
    Other(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized(msg) | Self::Other(msg) => f.write_str(msg),
        }
    }
}

async fn connect_socket(
    url: &str,
    token: &str,
    device_id: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    ConnectError,
> {
    let mut request = url
        .into_client_request()
        .map_err(|e| ConnectError::Other(format!("invalid gateway URL: {e}")))?;
    let headers = request.headers_mut();
    let bearer = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|e| ConnectError::Other(format!("invalid token header: {e}")))?;
    headers.insert("authorization", bearer);
    if let Ok(version) = HeaderValue::from_str(&PROTOCOL_VERSION.to_string()) {
        headers.insert(PROTOCOL_VERSION_HEADER, version);
    }
    if let Ok(device) = HeaderValue::from_str(device_id) {
        headers.insert(DEVICE_ID_HEADER, device);
    }
    match tokio_tungstenite::connect_async(request).await {
        Ok((ws, _response)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            let status = response.status().as_u16();
            let msg = format!("gateway handshake failed with HTTP {status}");
            if status == 401 {
                Err(ConnectError::Unauthorized(msg))
            } else {
                Err(ConnectError::Other(msg))
            }
        }
        Err(err) => Err(ConnectError::Other(format!(
            "gateway connect failed: {err}"
        ))),
    }
}

async fn connect_with_auth(
    ctx: &GatewayContext,
    url: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    ConnectError,
> {
    let token = ctx
        .auth
        .ensure_id_token()
        .await
        .map_err(|e| ConnectError::Other(e.user_message()))?;
    match connect_socket(url, &token, &ctx.device_id).await {
        Ok(ws) => Ok(ws),
        Err(ConnectError::Unauthorized(_)) => {
            let token = ctx
                .auth
                .force_refresh()
                .await
                .map_err(|e| ConnectError::Other(e.user_message()))?;
            connect_socket(url, &token, &ctx.device_id).await
        }
        Err(other) => Err(other),
    }
}

enum SocketEnd {
    Closed(String),
    Kicked,
}

async fn run_socket(
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    ctx: &GatewayContext,
) -> SocketEnd {
    let (mut write, mut read) = ws.split();
    let heartbeat = Duration::from_secs(ctx.heartbeat_secs.max(1));
    let mut tracker = HeartbeatTracker::new(ctx.max_missed);
    let mut ticker = tokio::time::interval(heartbeat);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticker.tick().await; // consume the immediate first tick

    loop {
        tokio::select! {
            _ = ctx.kick.notified() => {
                return SocketEnd::Kicked;
            }
            _ = ticker.tick() => {
                match tracker.on_tick() {
                    HeartbeatAction::SendPing => {
                        if let Err(err) = write.send(WsMessage::Ping(tokio_tungstenite::tungstenite::Bytes::from_static(b"bvx"))).await {
                            return SocketEnd::Closed(format!("heartbeat send failed: {err}"));
                        }
                    }
                    HeartbeatAction::Drop => {
                        return SocketEnd::Closed("live connection timed out (two missed heartbeats)".to_owned());
                    }
                }
            }
            incoming = read.next() => {
                match incoming {
                    Some(Ok(frame)) => {
                        tracker.on_inbound();
                        match frame {
                            WsMessage::Binary(bytes) => {
                                match decode_gateway_frame(&bytes) {
                                    Ok(frame) => {
                                        if ctx
                                            .events
                                            .send(CoreEvent::GatewayFrame {
                                                generation: ctx.generation,
                                                frame,
                                            })
                                            .await
                                            .is_err()
                                        {
                                            return SocketEnd::Closed("client core stopped".to_owned());
                                        }
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "ignoring undecodable gateway frame");
                                    }
                                }
                            }
                            WsMessage::Text(text) => {
                                tracing::warn!(text = %text.chars().take(200).collect::<String>(), "gateway sent a text frame");
                            }
                            WsMessage::Close(frame) => {
                                let reason = frame
                                    .map(|f| format!("server closed the connection ({}: {})", f.code, f.reason))
                                    .unwrap_or_else(|| "server closed the connection".to_owned());
                                return SocketEnd::Closed(reason);
                            }
                            WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
                        }
                    }
                    Some(Err(err)) => {
                        return SocketEnd::Closed(format!("live connection error: {err}"));
                    }
                    None => {
                        return SocketEnd::Closed("live connection ended".to_owned());
                    }
                }
            }
        }
    }
}

/// Long-running gateway task: connect, stream frames, heartbeat, reconnect with backoff.
pub async fn run_gateway(ctx: GatewayContext) {
    let mut backoff = Backoff::new();
    let mut first_attempt = true;
    let mut skip_delay = false;
    loop {
        if !first_attempt && !skip_delay {
            let delay = backoff.next_delay();
            tracing::debug!(?delay, "gateway reconnect backoff");
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = ctx.kick.notified() => {}
            }
        }
        first_attempt = false;
        skip_delay = false;

        let since = ctx.last_seq.load(Ordering::SeqCst);
        let url = build_gateway_url(&ctx.server_url, since);
        match connect_with_auth(&ctx, &url).await {
            Ok(ws) => {
                backoff.reset();
                tracing::debug!(since, "gateway connected");
                let _ = ctx
                    .events
                    .send(CoreEvent::GatewayConnected {
                        generation: ctx.generation,
                    })
                    .await;
                match run_socket(ws, &ctx).await {
                    SocketEnd::Closed(reason) => {
                        tracing::debug!(reason = %reason, "gateway disconnected");
                        let _ = ctx
                            .events
                            .send(CoreEvent::GatewayDisconnected {
                                generation: ctx.generation,
                                reason,
                            })
                            .await;
                    }
                    SocketEnd::Kicked => {
                        skip_delay = true;
                    }
                }
            }
            Err(err) => {
                tracing::debug!(error = %err, "gateway connect failed");
                let _ = ctx
                    .events
                    .send(CoreEvent::GatewayDisconnected {
                        generation: ctx.generation,
                        reason: err.to_string(),
                    })
                    .await;
            }
        }
    }
}

/// Convert a `reqwest`/network error style string into a [`CoreError::Network`].
pub fn network_error(context: &str, detail: impl std::fmt::Display) -> CoreError {
    CoreError::Network(format!("{context}: {detail}"))
}

/// Current time in ms (re-exported for transport diagnostics).
pub fn transport_now_ms() -> i64 {
    now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_exponentially_and_caps_at_30s() {
        let mut b = Backoff::new();
        // No jitter factor -> exact powers of two.
        assert_eq!(b.next_delay_with_factor(1.0), Duration::from_secs(1));
        assert_eq!(b.next_delay_with_factor(1.0), Duration::from_secs(2));
        assert_eq!(b.next_delay_with_factor(1.0), Duration::from_secs(4));
        assert_eq!(b.next_delay_with_factor(1.0), Duration::from_secs(8));
        assert_eq!(b.next_delay_with_factor(1.0), Duration::from_secs(16));
        assert_eq!(b.next_delay_with_factor(1.0), Duration::from_secs(30));
        assert_eq!(b.next_delay_with_factor(1.0), Duration::from_secs(30));

        // Jittered factors stay within [0.75, 1.25] of the base and never exceed the cap.
        let mut jittered = Backoff::new();
        let low = jittered.next_delay_with_factor(0.75);
        let high = jittered.next_delay_with_factor(1.25);
        assert_eq!(low, Duration::from_millis(750));
        assert_eq!(high, Duration::from_millis(2500));
        for _ in 0..10 {
            let d = jittered.next_delay();
            assert!(d <= Duration::from_secs(30), "delay {d:?} exceeds cap");
            assert!(d >= Duration::from_millis(1));
        }

        // Reset after a successful connection starts the sequence over.
        b.reset();
        assert_eq!(b.attempt(), 0);
        assert_eq!(b.next_delay_with_factor(1.0), Duration::from_secs(1));
    }

    #[test]
    fn heartbeat_drops_after_two_missed_pings_and_resets_on_inbound() {
        let mut tracker = HeartbeatTracker::new(GATEWAY_MAX_MISSED_HEARTBEATS);
        assert_eq!(tracker.on_tick(), HeartbeatAction::SendPing); // ping 1 sent
        assert_eq!(tracker.on_tick(), HeartbeatAction::SendPing); // ping 1 missed (1), ping 2 sent
        assert_eq!(tracker.missed(), 1);
        // Inbound traffic saves the connection.
        tracker.on_inbound();
        assert_eq!(tracker.missed(), 0);
        assert_eq!(tracker.on_tick(), HeartbeatAction::SendPing);
        assert_eq!(tracker.on_tick(), HeartbeatAction::SendPing); // missed 1
        assert_eq!(tracker.on_tick(), HeartbeatAction::Drop); // missed 2 -> reconnect
    }

    #[test]
    fn gateway_url_uses_ws_scheme_and_since() {
        assert_eq!(
            build_gateway_url("https://bvx.example.workers.dev/", 0),
            "wss://bvx.example.workers.dev/v1/gateway?since=0"
        );
        assert_eq!(
            build_gateway_url("http://127.0.0.1:8787", 42),
            "ws://127.0.0.1:8787/v1/gateway?since=42"
        );
    }
}
