//! Webhook endpoints: made with `agentd webhook-endpoints` and kept in Postgres. An endpoint belongs to one
//! organization for its whole life and is signed for with one to [`MAX_SECRETS`] secrets. The services here hold
//! every rule; the CLI, and later the admin API, only call them.

mod cache;
#[cfg(test)]
pub(crate) mod fakes;
pub mod secrets;
mod service;
mod store;
mod types;

pub use cache::EndpointCache;
pub use service::{EndpointError, WebhookEndpoints};
pub use store::{NativeWebhookEndpointsStore, StoreError, WebhookEndpointsStore};
pub use types::{Endpoint, EndpointResource, WebhookEndpoint};

/// The most secrets an endpoint signs with: each adds a signature to every delivery's header.
pub const MAX_SECRETS: usize = 5;
