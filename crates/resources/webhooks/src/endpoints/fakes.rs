//! An in-memory store of endpoints and secrets, for the services', cache's and sender's tests.

use parking_lot::Mutex;
use shared::Timestamp;
use shared::ports::secrets::ExposeSecret;

use super::secrets::{EndpointSecret, NativeEndpointSecretsStore, NewSecret};
use super::store::{NativeWebhookEndpointsStore, StoreError};
use super::types::{Endpoint, WebhookEndpoint};
use crate::sign::SigningSecret;

/// Endpoints, and each secret as `(endpoint, listed, value)`.
#[derive(Default)]
pub(crate) struct Memory {
    pub(crate) endpoints: Mutex<Vec<WebhookEndpoint>>,
    pub(crate) secrets: Mutex<Vec<(String, EndpointSecret, String)>>,
    /// Calls to `sending_one`.
    pub(crate) fetched: Mutex<usize>,
    /// When set, `sending_one` fails as a store that does not answer.
    pub(crate) down: Mutex<bool>,
    /// When set, the next `sending_one` reads the endpoint, then waits for this before it answers.
    pub(crate) paused: Mutex<Option<std::sync::Arc<tokio::sync::Notify>>>,
}

fn missing(what: &str) -> StoreError {
    StoreError::NotFound(what.to_owned())
}

impl Memory {
    /// One enabled endpoint `id` of `org` at `url`, signed with each of `values`.
    pub(crate) fn with(id: &str, org: &str, url: &str, values: &[&str]) -> Self {
        let me = Self::default();
        me.add(id, org, url, values);
        me
    }

    pub(crate) fn add(&self, id: &str, org: &str, url: &str, values: &[&str]) {
        let endpoint = WebhookEndpoint {
            id: id.into(),
            organization_id: org.into(),
            url: url.into(),
            enabled: true,
            created_at: Timestamp::now(),
        };
        self.endpoints.lock().push(endpoint);
        for (n, value) in values.iter().enumerate() {
            let listed = EndpointSecret {
                id: format!("whsk_{id}_{n}"),
                endpoint_id: id.into(),
                created_at: Timestamp::now(),
            };
            self.secrets.lock().push((id.into(), listed, (*value).into()));
        }
    }

    fn opened(&self, e: &WebhookEndpoint) -> Endpoint {
        let secrets = self.secrets.lock();
        let held = secrets.iter().filter(|(of, _, _)| *of == e.id);
        Endpoint {
            key: e.id.clone(),
            organization_id: e.organization_id.clone(),
            url: e.url.clone(),
            secrets: held.filter_map(|(_, _, v)| SigningSecret::parse(v)).collect(),
        }
    }
}

impl NativeWebhookEndpointsStore for Memory {
    async fn create(&self, endpoint: &WebhookEndpoint, secret: &NewSecret) -> Result<(), StoreError> {
        let held = self
            .endpoints
            .lock()
            .iter()
            .find(|e| {
                e.id == endpoint.id
                    || (e.organization_id == endpoint.organization_id && e.url == endpoint.url)
            })
            .map(|e| e.id.clone());
        if let Some(id) = held {
            return Err(StoreError::Exists(id));
        }
        self.endpoints.lock().push(endpoint.clone());
        self.push(&endpoint.id, secret);
        Ok(())
    }
    async fn list(&self, org: &str) -> Result<Vec<WebhookEndpoint>, StoreError> {
        Ok(self.endpoints.lock().iter().filter(|e| e.organization_id == org).cloned().collect())
    }
    async fn get(&self, org: &str, id: &str) -> Result<WebhookEndpoint, StoreError> {
        let endpoints = self.endpoints.lock();
        endpoints.iter().find(|e| e.organization_id == org && e.id == id).cloned().ok_or_else(|| missing(id))
    }
    async fn set_enabled(&self, org: &str, id: &str, enabled: bool) -> Result<(), StoreError> {
        let mut endpoints = self.endpoints.lock();
        let found = endpoints
            .iter_mut()
            .find(|e| e.organization_id == org && e.id == id)
            .ok_or_else(|| missing(id))?;
        found.enabled = enabled;
        Ok(())
    }
    async fn delete(&self, org: &str, id: &str) -> Result<(), StoreError> {
        let mut endpoints = self.endpoints.lock();
        let before = endpoints.len();
        endpoints.retain(|e| !(e.organization_id == org && e.id == id));
        match endpoints.len() < before {
            true => {
                self.secrets.lock().retain(|(of, _, _)| of != id);
                Ok(())
            }
            false => Err(missing(id)),
        }
    }
    async fn sending_one(&self, id: &str) -> Result<Option<Endpoint>, StoreError> {
        *self.fetched.lock() += 1;
        if *self.down.lock() {
            return Err(StoreError::Backend(shared::BackendError::new(std::io::Error::other("down"))));
        }
        let endpoints = self.endpoints.lock().clone();
        let found = endpoints.iter().find(|e| e.id == id && e.enabled).map(|e| self.opened(e));
        let paused = self.paused.lock().take();
        if let Some(go) = paused {
            go.notified().await;
        }
        Ok(found)
    }
}

impl Memory {
    fn push(&self, endpoint: &str, secret: &NewSecret) {
        let listed = EndpointSecret {
            id: secret.id.clone(),
            endpoint_id: endpoint.into(),
            created_at: Timestamp::now(),
        };
        self.secrets.lock().push((endpoint.into(), listed, secret.value.expose_secret().to_owned()));
    }

    /// The secrets of `org`'s endpoint `endpoint`; `NotFound` when it is not `org`'s.
    fn held(&self, org: &str, endpoint: &str) -> Result<Vec<EndpointSecret>, StoreError> {
        if !self.endpoints.lock().iter().any(|e| e.organization_id == org && e.id == endpoint) {
            return Err(missing(endpoint));
        }
        let secrets = self.secrets.lock();
        Ok(secrets.iter().filter(|(of, _, _)| of == endpoint).map(|(_, s, _)| s.clone()).collect())
    }
}

impl NativeEndpointSecretsStore for Memory {
    async fn create(
        &self,
        org: &str,
        endpoint: &str,
        secret: &NewSecret,
        at_most: usize,
    ) -> Result<bool, StoreError> {
        if self.held(org, endpoint)?.len() >= at_most {
            return Ok(false);
        }
        self.push(endpoint, secret);
        Ok(true)
    }
    async fn list(&self, org: &str, endpoint: &str) -> Result<Vec<EndpointSecret>, StoreError> {
        self.held(org, endpoint)
    }
    async fn delete(
        &self,
        org: &str,
        endpoint: &str,
        secret: &str,
        at_least: usize,
    ) -> Result<bool, StoreError> {
        let held = self.held(org, endpoint)?;
        if !held.iter().any(|s| s.id == secret) {
            return Err(missing(secret));
        }
        if held.len() <= at_least {
            return Ok(false);
        }
        self.secrets.lock().retain(|(of, s, _)| !(of == endpoint && s.id == secret));
        Ok(true)
    }
}
