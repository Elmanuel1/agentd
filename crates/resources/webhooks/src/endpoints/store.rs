//! The port the endpoint rows are kept behind.

use std::future::Future;

use shared::BackendError;
use shared::ports::BoxFuture;

use super::secrets::NewSecret;
use super::types::{Endpoint, WebhookEndpoint};

/// Store-level errors of endpoints and their secrets.
#[derive(Debug, Clone, thiserror::Error)]
pub enum StoreError {
    /// A row with this id, or an endpoint of the organization posting to this URL, exists already.
    #[error("{0} already exists")]
    Exists(String),
    /// No row has this id (in this organization).
    #[error("no {0}")]
    NotFound(String),
    /// The backing store failed, or a secret did not open.
    #[error("store backend: {0}")]
    Backend(#[source] BackendError),
}

/// Persistence port for endpoints. Every lookup but the sender's names the organization, so a caller acting for
/// one organization never reaches another's endpoint.
pub trait WebhookEndpointsStore: Send + Sync {
    /// `endpoint` and its first `secret`, in one transaction.
    fn create<'a>(
        &'a self,
        endpoint: &'a WebhookEndpoint,
        secret: &'a NewSecret,
    ) -> BoxFuture<'a, Result<(), StoreError>>;
    fn list<'a>(&'a self, org: &'a str) -> BoxFuture<'a, Result<Vec<WebhookEndpoint>, StoreError>>;
    fn get<'a>(&'a self, org: &'a str, id: &'a str) -> BoxFuture<'a, Result<WebhookEndpoint, StoreError>>;
    fn set_enabled<'a>(
        &'a self,
        org: &'a str,
        id: &'a str,
        enabled: bool,
    ) -> BoxFuture<'a, Result<(), StoreError>>;
    fn delete<'a>(&'a self, org: &'a str, id: &'a str) -> BoxFuture<'a, Result<(), StoreError>>;
    /// Every enabled endpoint with its secrets opened.
    fn sending(&self) -> BoxFuture<'_, Result<Vec<Endpoint>, StoreError>>;
    /// The endpoint `id` with its secrets opened, when it exists and is enabled.
    fn sending_one<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Option<Endpoint>, StoreError>>;
}

/// What an adapter implements to provide [`WebhookEndpointsStore`]; the methods are documented there.
pub trait NativeWebhookEndpointsStore: Send + Sync {
    fn create(
        &self,
        endpoint: &WebhookEndpoint,
        secret: &NewSecret,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn list(&self, org: &str) -> impl Future<Output = Result<Vec<WebhookEndpoint>, StoreError>> + Send;
    fn get(&self, org: &str, id: &str) -> impl Future<Output = Result<WebhookEndpoint, StoreError>> + Send;
    fn set_enabled(
        &self,
        org: &str,
        id: &str,
        enabled: bool,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn delete(&self, org: &str, id: &str) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn sending(&self) -> impl Future<Output = Result<Vec<Endpoint>, StoreError>> + Send;
    fn sending_one(&self, id: &str) -> impl Future<Output = Result<Option<Endpoint>, StoreError>> + Send;
}

impl<T: NativeWebhookEndpointsStore> WebhookEndpointsStore for T {
    fn create<'a>(
        &'a self,
        endpoint: &'a WebhookEndpoint,
        secret: &'a NewSecret,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeWebhookEndpointsStore::create(self, endpoint, secret))
    }
    fn list<'a>(&'a self, org: &'a str) -> BoxFuture<'a, Result<Vec<WebhookEndpoint>, StoreError>> {
        Box::pin(NativeWebhookEndpointsStore::list(self, org))
    }
    fn get<'a>(&'a self, org: &'a str, id: &'a str) -> BoxFuture<'a, Result<WebhookEndpoint, StoreError>> {
        Box::pin(NativeWebhookEndpointsStore::get(self, org, id))
    }
    fn set_enabled<'a>(
        &'a self,
        org: &'a str,
        id: &'a str,
        enabled: bool,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeWebhookEndpointsStore::set_enabled(self, org, id, enabled))
    }
    fn delete<'a>(&'a self, org: &'a str, id: &'a str) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeWebhookEndpointsStore::delete(self, org, id))
    }
    fn sending(&self) -> BoxFuture<'_, Result<Vec<Endpoint>, StoreError>> {
        Box::pin(NativeWebhookEndpointsStore::sending(self))
    }
    fn sending_one<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Option<Endpoint>, StoreError>> {
        Box::pin(NativeWebhookEndpointsStore::sending_one(self, id))
    }
}
