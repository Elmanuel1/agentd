//! The rules of secrets: every operation checks the endpoint is the organization's, an endpoint has one to
//! [`MAX_SECRETS`] secrets.

use std::sync::Arc;

use super::super::MAX_SECRETS;
use super::super::service::EndpointError;
use super::super::store::{StoreError, WebhookEndpointsStore};
use super::store::EndpointSecretsStore;
use super::types::{EndpointSecret, NewSecret};

/// Adding, listing and deleting the secrets of an organization's endpoints.
#[derive(Clone)]
pub struct EndpointSecrets {
    endpoints: Arc<dyn WebhookEndpointsStore>,
    secrets: Arc<dyn EndpointSecretsStore>,
}

impl EndpointSecrets {
    /// Over `endpoints` and `secrets`.
    pub fn new(endpoints: Arc<dyn WebhookEndpointsStore>, secrets: Arc<dyn EndpointSecretsStore>) -> Self {
        Self { endpoints, secrets }
    }

    /// A new secret for `org`'s endpoint `endpoint`: the only time its value is returned. Deliveries carry its
    /// signature beside the others' once each replica's endpoint cache reloads.
    pub async fn create(&self, org: &str, endpoint: &str) -> Result<NewSecret, EndpointError> {
        self.endpoints.get(org, endpoint).await?;
        if self.secrets.list(endpoint).await?.len() >= MAX_SECRETS {
            tracing::info!(endpoint = %endpoint, "webhooks: secret refused, the endpoint has the most it may");
            return Err(EndpointError::TooManySecrets);
        }
        let secret = NewSecret::generate();
        self.secrets.create(endpoint, &secret).await?;
        tracing::info!(endpoint = %endpoint, secret = %secret.id, "webhooks: secret created");
        Ok(secret)
    }

    /// The secrets of `org`'s endpoint `endpoint`, without their values.
    pub async fn list(&self, org: &str, endpoint: &str) -> Result<Vec<EndpointSecret>, EndpointError> {
        self.endpoints.get(org, endpoint).await?;
        Ok(self.secrets.list(endpoint).await?)
    }

    /// Delete `secret` of `org`'s endpoint `endpoint`, unless it is the endpoint's only one.
    pub async fn delete(&self, org: &str, endpoint: &str, secret: &str) -> Result<(), EndpointError> {
        self.endpoints.get(org, endpoint).await?;
        let held = self.secrets.list(endpoint).await?;
        if !held.iter().any(|s| s.id == secret) {
            return Err(StoreError::NotFound(format!("secret {secret} of endpoint {endpoint}")).into());
        }
        if held.len() == 1 {
            tracing::info!(endpoint = %endpoint, secret = %secret, "webhooks: deleting the last secret refused");
            return Err(EndpointError::LastSecret);
        }
        self.secrets.delete(endpoint, secret).await?;
        tracing::info!(endpoint = %endpoint, secret = %secret, "webhooks: secret deleted");
        Ok(())
    }
}

impl std::fmt::Debug for EndpointSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EndpointSecrets").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
