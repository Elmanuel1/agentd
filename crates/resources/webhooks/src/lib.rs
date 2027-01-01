//! webhooks: the deliveries live sends an organization's endpoints, built
//! and signed as live builds them (Standard Webhooks, `user-agent:
//! Claude-Platform`). Endpoints and their secrets are made with `agentd
//! webhook-endpoints` ([`WebhookEndpoints`], [`EndpointSecrets`]). Each event is
//! written in the commit of the change it reports, one row per enabled
//! endpoint of its organization; the change feed hands each new row to
//! [`WebhookSender`], which posts it, retries twice about 31 s apart, then
//! drops it (H-1 to H-4).

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

mod endpoints;
mod event;
mod metrics;
mod sender;
mod sign;

pub use endpoints::secrets::{
    EndpointSecret, EndpointSecrets, EndpointSecretsStore, NativeEndpointSecretsStore, NewSecret,
    SecretResource,
};
pub use endpoints::{
    Endpoint, EndpointCache, EndpointError, EndpointResource, MAX_SECRETS, NativeWebhookEndpointsStore,
    StoreError, WebhookEndpoint, WebhookEndpoints, WebhookEndpointsStore,
};
pub use event::{Delivery, EventKind, event};
pub use sender::{DeliveryMarks, NativeDeliveryMarks, WebhookSender};
pub use sign::{SigningSecret, sign, signatures};
