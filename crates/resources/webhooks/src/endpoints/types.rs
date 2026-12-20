//! What an endpoint is, as it is kept and as the sender posts to it.

use shared::{Resource, Timestamp};

use crate::sign::SigningSecret;

/// Marker for generated `whep_…` ids.
#[derive(Debug, Clone, Copy)]
pub struct EndpointResource;
impl Resource for EndpointResource {
    const PREFIX: &'static str = "whep";
    const LABEL: &'static str = "webhook endpoint";
}

/// One endpoint as it is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookEndpoint {
    /// Its id, unique across organizations.
    pub id: String,
    /// The organization whose events it receives; never changes.
    pub organization_id: String,
    /// Where deliveries are posted.
    pub url: String,
    /// Whether new events are delivered to it.
    pub enabled: bool,
    /// When it was made.
    pub created_at: Timestamp,
}

/// An enabled endpoint as the sender posts to it: its URL and every secret, opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Its id.
    pub key: String,
    /// Its organization.
    pub organization_id: String,
    /// Where deliveries are posted.
    pub url: String,
    /// What signs them, one signature each.
    pub secrets: Vec<SigningSecret>,
}
