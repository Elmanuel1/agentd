//! The port secret rows are kept behind; the adapter seals each value. Each call names the endpoint's
//! organization, and each write runs in one transaction that holds the endpoint's row, so the count it checks is
//! the count it changes.

use std::future::Future;

use shared::ports::BoxFuture;

use super::super::store::StoreError;
use super::types::{EndpointSecret, NewSecret};

/// Persistence port for the secrets of an organization's endpoints. An endpoint that is not `org`'s is
/// `NotFound`.
pub trait EndpointSecretsStore: Send + Sync {
    /// Add `secret` unless the endpoint holds `at_most` secrets already; false when it does.
    fn create<'a>(
        &'a self,
        org: &'a str,
        endpoint: &'a str,
        secret: &'a NewSecret,
        at_most: usize,
    ) -> BoxFuture<'a, Result<bool, StoreError>>;
    fn list<'a>(
        &'a self,
        org: &'a str,
        endpoint: &'a str,
    ) -> BoxFuture<'a, Result<Vec<EndpointSecret>, StoreError>>;
    /// Delete `secret` unless the endpoint would keep fewer than `at_least` secrets; false when it would.
    fn delete<'a>(
        &'a self,
        org: &'a str,
        endpoint: &'a str,
        secret: &'a str,
        at_least: usize,
    ) -> BoxFuture<'a, Result<bool, StoreError>>;
}

/// What an adapter implements to provide [`EndpointSecretsStore`]; the methods are documented there.
pub trait NativeEndpointSecretsStore: Send + Sync {
    fn create(
        &self,
        org: &str,
        endpoint: &str,
        secret: &NewSecret,
        at_most: usize,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;
    fn list(
        &self,
        org: &str,
        endpoint: &str,
    ) -> impl Future<Output = Result<Vec<EndpointSecret>, StoreError>> + Send;
    fn delete(
        &self,
        org: &str,
        endpoint: &str,
        secret: &str,
        at_least: usize,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;
}

impl<T: NativeEndpointSecretsStore> EndpointSecretsStore for T {
    fn create<'a>(
        &'a self,
        org: &'a str,
        endpoint: &'a str,
        secret: &'a NewSecret,
        at_most: usize,
    ) -> BoxFuture<'a, Result<bool, StoreError>> {
        Box::pin(NativeEndpointSecretsStore::create(self, org, endpoint, secret, at_most))
    }
    fn list<'a>(
        &'a self,
        org: &'a str,
        endpoint: &'a str,
    ) -> BoxFuture<'a, Result<Vec<EndpointSecret>, StoreError>> {
        Box::pin(NativeEndpointSecretsStore::list(self, org, endpoint))
    }
    fn delete<'a>(
        &'a self,
        org: &'a str,
        endpoint: &'a str,
        secret: &'a str,
        at_least: usize,
    ) -> BoxFuture<'a, Result<bool, StoreError>> {
        Box::pin(NativeEndpointSecretsStore::delete(self, org, endpoint, secret, at_least))
    }
}
