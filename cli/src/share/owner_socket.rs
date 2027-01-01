//! The production driver of the owner agent: a signed WebSocket to the relay that is kept open with
//! reconnect and back-off.
//!
//! Frames from the relay (`hello`, `request_pending`, `request_updated`, `job`, `job_cancel`) are
//! handed to the [`OwnerAgent`]; what the agent emits (`job_head`, `job_chunk`, `job_end`, `job_error`)
//! is written back. The agent decides everything (grants, limits, signatures, the key); this module
//! only moves frames. No frame text is ever logged: events carry ids and counts only.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arce_base::collab::client::OwnerClient;
use arce_base::collab::clock::Clock;
use arce_base::collab::owner_agent::OwnerAgent;
use arce_base::collab::protocol::{AccessRequestView, OwnerFrame, PROTOCOL_VERSION, RelayFrame, RequestStatus};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderName;
use tokio_util::sync::CancellationToken;

use super::relay_http::websocket_base;
use crate::settings::ShareSettings;

/// Reconnect delays: `initial * 2^attempt`, capped at `max`, with up to `jitter_percent` of random
/// spread either way. Every number comes from the settings.
#[derive(Clone, Debug)]
pub struct Backoff {
    initial_ms: u64,
    max_ms: u64,
    jitter_percent: u64,
    attempt: u32,
}

impl Backoff {
    pub fn new(initial_ms: u64, max_ms: u64, jitter_percent: u64) -> Backoff {
        Backoff {
            initial_ms: initial_ms.max(1),
            max_ms: max_ms.max(initial_ms.max(1)),
            jitter_percent: jitter_percent.min(100),
            attempt: 0,
        }
    }

    pub fn from_settings(s: &ShareSettings) -> Backoff {
        Backoff::new(s.reconnect_initial_ms, s.reconnect_max_ms, s.reconnect_jitter_percent)
    }

    /// The next wait. [unit] is a random number in `0.0..=1.0` (0.5 = no spread).
    pub fn next_delay(&mut self, unit: f64) -> Duration {
        let base = self.initial_ms.saturating_mul(1u64.checked_shl(self.attempt.min(40)).unwrap_or(u64::MAX)).min(self.max_ms);
        self.attempt = self.attempt.saturating_add(1);
        let spread = (unit.clamp(0.0, 1.0) * 2.0 - 1.0) * self.jitter_percent as f64 / 100.0;
        let ms = (base as f64 * (1.0 + spread)).round().max(1.0) as u64;
        Duration::from_millis(ms.min(self.max_ms))
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

#[derive(Clone, Debug)]
pub struct SocketConfig {
    /// `http(s)://relay`
    pub relay_url: String,
    pub connect_timeout: Duration,
    /// A socket that is silent for this long (the relay pings) is dropped and opened again.
    pub idle_timeout: Duration,
    pub backoff: Backoff,
}

impl SocketConfig {
    pub fn from_settings(relay_url: &str, s: &ShareSettings) -> SocketConfig {
        SocketConfig {
            relay_url: relay_url.trim_end_matches('/').to_string(),
            connect_timeout: Duration::from_secs(s.connect_timeout_secs),
            idle_timeout: Duration::from_secs(s.socket_idle_secs),
            backoff: Backoff::from_settings(s),
        }
    }
}

#[derive(Clone, Debug)]
pub enum SocketEvent {
    Connecting,
    Connected,
    Disconnected { reason: String, retry_in: Duration },
    RequestPending(Box<AccessRequestView>),
    RequestUpdated { request_id: String, status: RequestStatus },
}

/// Keeps the owner socket open until [stop] is cancelled.
pub async fn run(
    mut cfg: SocketConfig,
    owner: OwnerClient,
    agent: Arc<OwnerAgent>,
    clock: Arc<dyn Clock>,
    events: mpsc::UnboundedSender<SocketEvent>,
    stop: CancellationToken,
) {
    loop {
        if stop.is_cancelled() {
            return;
        }
        let _ = events.send(SocketEvent::Connecting);
        let end = session(&cfg, &owner, &agent, &*clock, &events, &stop).await;
        if stop.is_cancelled() {
            return;
        }
        if end.reached_hello {
            cfg.backoff.reset();
        }
        let retry_in = cfg.backoff.next_delay(rand::random::<f64>());
        let _ = events.send(SocketEvent::Disconnected { reason: end.reason, retry_in });
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(retry_in) => {}
        }
    }
}

struct SessionEnd {
    reached_hello: bool,
    reason: String,
}

fn ended(reached_hello: bool, reason: impl Into<String>) -> SessionEnd {
    SessionEnd { reached_hello, reason: reason.into() }
}

async fn session(
    cfg: &SocketConfig,
    owner: &OwnerClient,
    agent: &Arc<OwnerAgent>,
    clock: &dyn Clock,
    events: &mpsc::UnboundedSender<SocketEvent>,
    stop: &CancellationToken,
) -> SessionEnd {
    // a fresh signature for every attempt
    let signed = owner.socket(clock);
    let url = format!("{}{}", websocket_base(&cfg.relay_url), signed.target);
    let mut request = match url.into_client_request() {
        Ok(r) => r,
        Err(_) => return ended(false, "invalid relay address"),
    };
    for (k, v) in &signed.headers {
        if let (Ok(name), Ok(value)) = (k.parse::<HeaderName>(), v.parse()) {
            request.headers_mut().insert(name, value);
        }
    }
    let connector = tokio_tungstenite::Connector::Rustls(Arc::new(arce_base::http::tls_client_config(false)));
    let connect = tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(connector));
    let ws = tokio::select! {
        _ = stop.cancelled() => return ended(false, "stopped"),
        r = tokio::time::timeout(cfg.connect_timeout, connect) => match r {
            Err(_) => return ended(false, "timed out connecting"),
            Ok(Err(e)) => return ended(false, describe_connect_error(&e)),
            Ok(Ok((ws, _))) => ws,
        },
    };
    let (mut sink, mut stream) = ws.split();

    // the relay's first frame is `hello`
    let hello = tokio::select! {
        _ = stop.cancelled() => return ended(false, "stopped"),
        r = tokio::time::timeout(cfg.connect_timeout, stream.next()) => r,
    };
    match hello {
        Ok(Some(Ok(Message::Text(t)))) => match serde_json::from_str::<RelayFrame>(t.as_str()) {
            Ok(RelayFrame::Hello { protocol, owner_id }) if protocol == PROTOCOL_VERSION && owner_id == owner.owner_id() => {}
            Ok(RelayFrame::Hello { .. }) => return ended(false, "relay version or owner mismatch"),
            _ => return ended(false, "unexpected first reply from the relay"),
        },
        _ => return ended(false, "no first reply from the relay"),
    }
    let _ = events.send(SocketEvent::Connected);

    let (out_tx, mut out_rx) = mpsc::channel::<OwnerFrame>(256);
    let active: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
    let mut last_seen = tokio::time::Instant::now();
    let reason = loop {
        let silent_for = last_seen.elapsed();
        let left = cfg.idle_timeout.saturating_sub(silent_for);
        tokio::select! {
            _ = stop.cancelled() => break "stopped".to_string(),
            _ = tokio::time::sleep(left) => break "the relay went silent".to_string(),
            Some(frame) = out_rx.recv() => {
                let Ok(text) = serde_json::to_string(&frame) else { continue };
                if sink.send(Message::text(text)).await.is_err() {
                    break "can no longer send".to_string();
                }
            }
            msg = stream.next() => {
                last_seen = tokio::time::Instant::now();
                match msg {
                    Some(Ok(Message::Text(t))) => match serde_json::from_str::<RelayFrame>(t.as_str()) {
                        Ok(RelayFrame::Job(job)) => {
                            let (agent, tx, active) = (Arc::clone(agent), out_tx.clone(), Arc::clone(&active));
                            let id = job.job_id.clone();
                            active.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone());
                            tokio::spawn(async move {
                                agent.handle_job(job, &tx).await;
                                active.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                            });
                        }
                        Ok(RelayFrame::JobCancel { job_id }) => agent.cancel_job(&job_id),
                        Ok(RelayFrame::RequestPending { request }) => { let _ = events.send(SocketEvent::RequestPending(Box::new(request))); }
                        Ok(RelayFrame::RequestUpdated { request_id, status }) => { let _ = events.send(SocketEvent::RequestUpdated { request_id, status }); }
                        Ok(RelayFrame::Hello { .. }) => {}
                        // unknown frame types are ignored
                        Err(_) => {}
                    },
                    Some(Ok(Message::Ping(p))) => { let _ = sink.send(Message::Pong(p)).await; }
                    Some(Ok(Message::Close(_))) | None => break "the relay closed the connection".to_string(),
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break "the connection dropped".to_string(),
                }
            }
        }
    };
    // a job whose guest can no longer be answered stops (and is charged for what was used)
    let running: Vec<String> = active.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect();
    for id in running {
        agent.cancel_job(&id);
    }
    let _ = sink.send(Message::Close(None)).await;
    ended(true, reason)
}

fn describe_connect_error(e: &tokio_tungstenite::tungstenite::Error) -> String {
    use tokio_tungstenite::tungstenite::Error;
    match e {
        Error::Http(resp) => match resp.status().as_u16() {
            401 | 403 => "the relay refused (wrong key or not registered; you may need to run ainum share owner register again)".into(),
            503 => "the relay is not accepting connections right now".into(),
            code => format!("the relay returned HTTP {code}"),
        },
        Error::Tls(_) => "TLS connection failed (check the certificate)".into(),
        Error::Io(_) => "can't reach the relay".into(),
        _ => "couldn't connect to the relay".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_the_cap_and_resets() {
        let mut b = Backoff::new(1000, 8000, 0);
        let waits: Vec<u64> = (0..6).map(|_| b.next_delay(0.5).as_millis() as u64).collect();
        assert_eq!(waits, vec![1000, 2000, 4000, 8000, 8000, 8000]);
        b.reset();
        assert_eq!(b.next_delay(0.5).as_millis(), 1000);
    }

    #[test]
    fn backoff_jitter_stays_inside_its_bounds() {
        let mut b = Backoff::new(1000, 60_000, 20);
        assert_eq!(b.next_delay(0.0).as_millis(), 800);
        let mut b = Backoff::new(1000, 60_000, 20);
        assert_eq!(b.next_delay(1.0).as_millis(), 1200);
        let mut b = Backoff::new(1000, 1000, 100);
        assert!(b.next_delay(1.0).as_millis() <= 1000, "never above the cap");
        let mut b = Backoff::new(0, 0, 500);
        assert!(b.next_delay(0.0).as_millis() >= 1);
        let mut b = Backoff::new(1000, 5000, 0);
        for _ in 0..200 {
            assert!(b.next_delay(0.5).as_millis() <= 5000, "a long outage cannot overflow");
        }
    }

    #[test]
    fn the_config_comes_from_the_settings() {
        let s = ShareSettings {
            reconnect_initial_ms: 10,
            reconnect_max_ms: 20,
            connect_timeout_secs: 3,
            socket_idle_secs: 9,
            ..Default::default()
        };
        let c = SocketConfig::from_settings("https://r.test/", &s);
        assert_eq!(c.relay_url, "https://r.test");
        assert_eq!((c.connect_timeout, c.idle_timeout), (Duration::from_secs(3), Duration::from_secs(9)));
    }
}
