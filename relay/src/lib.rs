//! The AInum collaboration relay: a rendezvous between key owners and guests.
//!
//! The relay authenticates owners and guests, queues access requests, mints and meters grants and forwards
//! guest requests to the owner's agent over a WebSocket. It never receives, stores or logs an API key: the
//! owner agent adds the key locally. See `spec/collab/README.md`.
//!
//! Use [`serve`] to run it until Ctrl-C, or [`start`] to run it in the background (tests, embedding).

pub mod api;
pub mod config;
pub mod error;
pub mod openai;
pub mod state;
pub mod ws;

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use arce_base::collab::clock::{Clock, SystemClock};
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use tokio::task::JoinHandle;

pub use config::{LogSink, RelayConfig};
pub use state::Relay;

async fn not_found() -> Response {
    error::ApiError::not_found("not_found", "no such endpoint").into_response()
}

/// The HTTP router of a relay.
pub fn router(relay: Arc<Relay>) -> Router {
    let limit = relay.cfg.max_body_bytes;
    Router::new()
        .route("/healthz", get(api::health))
        .route("/v1/collab/health", get(api::health))
        .route("/v1/collab/owners", post(api::register_owner))
        .route("/v1/collab/owner", delete(api::deregister_owner))
        .route("/v1/collab/owner/pairing-code", post(api::rotate_pairing_code))
        .route("/v1/collab/owner/ws", get(ws::owner_ws))
        .route("/v1/collab/owner/requests", get(api::list_requests))
        .route("/v1/collab/owner/requests/{id}/decision", post(api::decide))
        .route("/v1/collab/owner/grants", get(api::list_grants))
        .route("/v1/collab/owner/grants/{id}/update", post(api::update_grant))
        .route("/v1/collab/owner/grants/{id}/revoke", post(api::revoke_grant))
        .route("/v1/collab/owner/grants/{id}/usage", get(api::grant_usage))
        .route("/v1/collab/owners/{owner_id}/requests", post(api::create_request))
        .route("/v1/collab/requests/{id}", get(api::poll_request).delete(api::cancel_request))
        .route("/v1/collab/grant", get(openai::grant_info))
        .route("/v1/models", get(openai::models))
        .route("/v1/chat/completions", post(openai::chat))
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(limit))
        .with_state(relay)
}

/// A relay running in the background.
pub struct RunningRelay {
    pub addr: SocketAddr,
    pub relay: Arc<Relay>,
    server: JoinHandle<io::Result<()>>,
    sweeper: JoinHandle<()>,
}

impl RunningRelay {
    /// Stops accepting, closes the owner sockets, waits (up to `grace`) for running requests and writes a last snapshot.
    pub async fn shutdown(self, grace: Duration) -> io::Result<()> {
        self.relay.shutdown.cancel();
        self.sweeper.abort();
        let res = match tokio::time::timeout(grace, self.server).await {
            Ok(joined) => joined.map_err(io::Error::other)?,
            Err(_) => Ok(()),
        };
        self.relay.save_snapshot()?;
        res
    }
}

/// Binds `cfg.listen`, restores the snapshot if there is one and serves in the background.
pub async fn start(cfg: RelayConfig, clock: Arc<dyn Clock>) -> io::Result<RunningRelay> {
    let listener = tokio::net::TcpListener::bind(cfg.listen).await?;
    let addr = listener.local_addr()?;
    let relay = Relay::new(cfg, clock);
    if relay.load_snapshot()? {
        relay.log("state restored");
    }
    let app = router(Arc::clone(&relay)).into_make_service_with_connect_info::<SocketAddr>();
    let stop = relay.shutdown.clone();
    let server =
        tokio::spawn(async move { axum::serve(listener, app).with_graceful_shutdown(async move { stop.cancelled().await }).await });
    let sweeper = {
        let relay = Arc::clone(&relay);
        tokio::spawn(async move {
            let every = Duration::from_secs(relay.cfg.sweep_interval_secs.max(1));
            let snapshot_every = Duration::from_secs(relay.cfg.snapshot_interval_secs.max(1));
            let mut last_snapshot = tokio::time::Instant::now();
            let mut tick = tokio::time::interval(every);
            loop {
                tick.tick().await;
                relay.sweep();
                if last_snapshot.elapsed() >= snapshot_every {
                    last_snapshot = tokio::time::Instant::now();
                    if let Err(e) = relay.save_snapshot() {
                        relay.log(&format!("snapshot failed: {e}"));
                    }
                }
            }
        })
    };
    relay.log(&format!("listening on {addr}"));
    Ok(RunningRelay { addr, relay, server, sweeper })
}

/// Runs the relay until Ctrl-C. This is the entry point for embedding (`relay::serve(config)`).
pub async fn serve(cfg: RelayConfig) -> io::Result<()> {
    let running = start(cfg, Arc::new(SystemClock)).await?;
    tokio::signal::ctrl_c().await?;
    let grace = Duration::from_secs(running.relay.cfg.shutdown_grace_secs);
    running.shutdown(grace).await
}
