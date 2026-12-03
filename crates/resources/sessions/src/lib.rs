//! sessions — the Session entity: CRUD, the append-only event log,
//! SSE streaming, the status state machine, resources, and outcome intake.
//!
//! Boundary: this crate is **control-plane data**. The agent loop (the
//! `engine` crate) reads and writes sessions through [`steps::Steps`].
//!
//! Live-verified shapes: session object (embeds the full agent snapshot),
//! `sesn_` ids, `status: idle` on create, `outcome_evaluations: []`,
//! `stats {active_seconds, duration_seconds}`, usage block with
//! present-and-null `cache_creation`.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

pub mod events;
pub mod live;
pub mod live_feed;
pub mod mcp;
pub mod retention;
pub mod routes;
pub mod service;
pub mod signals;
pub mod steps;
pub mod store;
pub mod types;

use std::sync::Arc;

use shared::Module;
use shared::beta::BetaGate;

pub use events::{Event, EventId, EventPayload, StopReason};
pub use service::{
    NativeSessionDeps, NativeSessionWork, SessionDeps, SessionWork, SessionsService, Streams, Subscription,
};
pub use store::{
    NativeSessionEventLog, NativeSessionEventReads, NativeSessionsStore, SessionEventLog, SessionEventReads,
    SessionsStore,
};
pub use types::{Session, SessionId, SessionStatus};

/// The sessions module: its routes, behind the Managed Agents beta.
pub fn module(service: Arc<SessionsService>) -> Module {
    Module::new(routes::router(), service).with_beta(BetaGate::managed(&["/v1/sessions"]))
}
