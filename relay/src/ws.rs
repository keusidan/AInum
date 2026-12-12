//! The owner socket: the owner agent keeps one outbound WebSocket to the relay. Access requests arrive on
//! it as events and guest requests as jobs; the agent answers with job frames.

use std::sync::Arc;
use std::time::{Duration, Instant};

use arce_base::collab::protocol::{OwnerFrame, PROTOCOL_VERSION, RelayFrame};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::Response;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::api::{App, Ctx, Peer, owner_auth, pending_requests};
use crate::error::ApiError;
use crate::state::{JobEvent, Owner, OwnerConn, Relay};

pub async fn owner_ws(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, Bytes::new());
    let owner = owner_auth(&app, &ctx)?;
    let max = app.cfg.max_ws_message_bytes;
    Ok(ws.max_message_size(max).on_upgrade(move |socket| owner_socket(app, owner, socket)))
}

fn to_json(frame: &RelayFrame) -> String {
    serde_json::to_string(frame).expect("serializable")
}

async fn owner_socket(app: Arc<Relay>, owner: Owner, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::channel::<String>(256);
    let conn_id = app.next_conn_id();
    let close = CancellationToken::new();
    if let Some(old) = app.st().conns.insert(owner.owner_id.clone(), OwnerConn { conn_id, tx: tx.clone(), close: close.clone() }) {
        old.close.cancel();
    }
    app.log(&format!("owner online id={} conn={conn_id}", owner.owner_id));
    let _ = tx.try_send(to_json(&RelayFrame::Hello { protocol: PROTOCOL_VERSION, owner_id: owner.owner_id.clone() }));
    for r in pending_requests(&app, &owner.owner_id) {
        let _ = tx.try_send(to_json(&RelayFrame::RequestPending { request: r }));
    }
    let ping_every = Duration::from_secs(app.cfg.ws_ping_secs.max(1));
    let mut ping = tokio::time::interval(ping_every);
    ping.tick().await;
    let mut last_seen = Instant::now();
    loop {
        tokio::select! {
            _ = close.cancelled() => break,
            _ = app.shutdown.cancelled() => break,
            out = rx.recv() => match out {
                Some(text) => if sink.send(Message::Text(text.into())).await.is_err() { break },
                None => break,
            },
            _ = ping.tick() => {
                if last_seen.elapsed() > ping_every * 3 { break; }
                if sink.send(Message::Ping(Bytes::new())).await.is_err() { break; }
            }
            msg = stream.next() => match msg {
                Some(Ok(Message::Text(t))) => {
                    last_seen = Instant::now();
                    match serde_json::from_str::<OwnerFrame>(t.as_str()) {
                        Ok(frame) => dispatch(&app, &owner.owner_id, frame, &tx).await,
                        Err(_) => app.log(&format!("owner {} sent an unreadable frame", owner.owner_id)),
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => last_seen = Instant::now(),
            },
        }
    }
    let _ = sink.send(Message::Close(None)).await;
    let mut st = app.st();
    if st.conns.get(&owner.owner_id).is_some_and(|c| c.conn_id == conn_id) {
        st.conns.remove(&owner.owner_id);
    }
    let orphaned: Vec<String> = st.jobs.iter().filter(|(_, s)| s.owner_id == owner.owner_id).map(|(id, _)| id.clone()).collect();
    for id in orphaned {
        if let Some(slot) = st.jobs.get(&id) {
            let _ = slot.tx.try_send(JobEvent::Error {
                status: 503,
                code: "owner_unavailable".into(),
                message: "the owner went offline".into(),
            });
        }
    }
    drop(st);
    app.log(&format!("owner offline id={} conn={conn_id}", owner.owner_id));
}

/// Hands a frame of the owner to the HTTP handler that waits for the job.
async fn dispatch(app: &Relay, owner_id: &str, frame: OwnerFrame, to_owner: &mpsc::Sender<String>) {
    let job_id = frame.job_id().to_string();
    let slot_tx = {
        let st = app.st();
        st.jobs.get(&job_id).filter(|s| s.owner_id == owner_id).map(|s| s.tx.clone())
    };
    let Some(slot_tx) = slot_tx else { return };
    let event = match frame {
        OwnerFrame::JobHead { status, content_type, .. } => JobEvent::Head { status, content_type },
        OwnerFrame::JobChunk { data_b64, .. } => match base64::engine::general_purpose::STANDARD.decode(data_b64) {
            Ok(b) => JobEvent::Chunk(b),
            Err(_) => JobEvent::Error { status: 502, code: "owner_protocol_error".into(), message: "invalid chunk encoding".into() },
        },
        OwnerFrame::JobEnd { usage, .. } => JobEvent::End(usage),
        OwnerFrame::JobError { status, code, message, .. } => JobEvent::Error { status, code, message },
    };
    let idle = Duration::from_secs(app.cfg.job_idle_timeout_secs);
    if !matches!(tokio::time::timeout(idle, slot_tx.send(event)).await, Ok(Ok(()))) {
        // the guest is gone or too slow: stop the job at the owner
        app.st().jobs.remove(&job_id);
        let _ = to_owner.try_send(to_json(&RelayFrame::JobCancel { job_id }));
    }
}
