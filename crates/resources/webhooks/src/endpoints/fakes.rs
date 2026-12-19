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
        if self.endpoints.lock().iter().any(|e| e.id == endpoint.id) {
            return Err(StoreError::Exists(endpoint.id.clone()));
        }
        self.endpoints.lock().push(endpoint.clone());
        NativeEndpointSecretsStore::create(self, &endpoint.id, secret).await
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
    async fn sending(&self) -> Result<Vec<Endpoint>, StoreError> {
        let endpoints = self.endpoints.lock().clone();
        Ok(endpoints.iter().filter(|e| e.enabled).map(|e| self.opened(e)).collect())
    }
    async fn sending_one(&self, id: &str) -> Result<Option<Endpoint>, StoreError> {
        *self.fetched.lock() += 1;
        let endpoints = self.endpoints.lock().clone();
        Ok(endpoints.iter().find(|e| e.id == id && e.enabled).map(|e| self.opened(e)))
    }
}

impl NativeEndpointSecretsStore for Memory {
    async fn create(&self, endpoint: &str, secret: &NewSecret) -> Result<(), StoreError> {
        let listed = EndpointSecret {
            id: secret.id.clone(),
            endpoint_id: endpoint.into(),
            created_at: Timestamp::now(),
        };
        self.secrets.lock().push((endpoint.into(), listed, secret.value.expose_secret().to_owned()));
        Ok(())
    }
    async fn list(&self, endpoint: &str) -> Result<Vec<EndpointSecret>, StoreError> {
        Ok(self
            .secrets
            .lock()
            .iter()
            .filter(|(of, _, _)| of == endpoint)
            .map(|(_, s, _)| s.clone())
            .collect())
    }
    async fn delete(&self, endpoint: &str, secret: &str) -> Result<(), StoreError> {
        self.secrets.lock().retain(|(of, s, _)| !(of == endpoint && s.id == secret));
        Ok(())
    }
}
