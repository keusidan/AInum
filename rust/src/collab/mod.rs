//! Collaboration: an owner lets a guest use the owner's models without ever handing over the API key.
//!
//! The guest talks to a relay with an OpenAI-compatible request and a grant token; the relay forwards the
//! request to the owner's agent, which calls the provider with the real key and streams the answer back.
//! This module is the pure logic (types, scopes, metering, signing, the owner agent core and request
//! builders for both clients); the relay server is the `ainum-relay` crate. The protocol is specified in
//! `spec/collab/README.md`, with golden vectors in `spec/collab/vectors/`.

pub mod chat;
pub mod client;
pub mod clock;
pub mod crypto;
pub mod grant;
pub mod meter;
pub mod owner_agent;
pub mod protocol;
pub mod scope;

pub use clock::{Clock, ManualClock, SystemClock};
pub use grant::{Grant, GrantRuntime, GrantState, UseRequest};
pub use meter::{Meter, UseError};
pub use scope::{Budget, Scope, ScopeError, ScopeLimits};
