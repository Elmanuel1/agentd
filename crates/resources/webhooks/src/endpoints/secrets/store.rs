//! The port secret rows are kept behind; the adapter seals each value.

use std::future::Future;

use shared::ports::BoxFuture;

use super::super::store::StoreError;
use super::types::{EndpointSecret, NewSecret};

/// Persistence port for the secrets of an endpoint whose organization the caller has checked.
pub trait EndpointSecretsStore: Send + Sync {
    fn create<'a>(
        &'a self,
        endpoint: &'a str,
        secret: &'a NewSecret,
    ) -> BoxFuture<'a, Result<(), StoreError>>;
    fn list<'a>(&'a self, endpoint: &'a str) -> BoxFuture<'a, Result<Vec<EndpointSecret>, StoreError>>;
    fn delete<'a>(&'a self, endpoint: &'a str, secret: &'a str) -> BoxFuture<'a, Result<(), StoreError>>;
}

/// What an adapter implements to provide [`EndpointSecretsStore`]; the methods are documented there.
pub trait NativeEndpointSecretsStore: Send + Sync {
    fn create(
        &self,
        endpoint: &str,
        secret: &NewSecret,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn list(&self, endpoint: &str) -> impl Future<Output = Result<Vec<EndpointSecret>, StoreError>> + Send;
    fn delete(&self, endpoint: &str, secret: &str) -> impl Future<Output = Result<(), StoreError>> + Send;
}

impl<T: NativeEndpointSecretsStore> EndpointSecretsStore for T {
    fn create<'a>(
        &'a self,
        endpoint: &'a str,
        secret: &'a NewSecret,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeEndpointSecretsStore::create(self, endpoint, secret))
    }
    fn list<'a>(&'a self, endpoint: &'a str) -> BoxFuture<'a, Result<Vec<EndpointSecret>, StoreError>> {
        Box::pin(NativeEndpointSecretsStore::list(self, endpoint))
    }
    fn delete<'a>(&'a self, endpoint: &'a str, secret: &'a str) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeEndpointSecretsStore::delete(self, endpoint, secret))
    }
}
