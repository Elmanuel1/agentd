//! The rules of secrets: every operation reaches the endpoint only through its organization, and an endpoint has
//! one to [`MAX_SECRETS`] secrets.

use std::sync::Arc;

use super::super::MAX_SECRETS;
use super::super::service::EndpointError;
use super::store::EndpointSecretsStore;
use super::types::{EndpointSecret, NewSecret};

/// Adding, listing and deleting the secrets of an organization's endpoints.
#[derive(Clone)]
pub struct EndpointSecrets {
    secrets: Arc<dyn EndpointSecretsStore>,
}

impl EndpointSecrets {
    /// Over `secrets`.
    pub fn new(secrets: Arc<dyn EndpointSecretsStore>) -> Self {
        Self { secrets }
    }

    /// A new secret for `org`'s endpoint `endpoint`: the only time its value is returned. Deliveries carry its
    /// signature beside the others' from the commit on.
    #[tracing::instrument(
        skip_all,
        name = "webhooks.endpoints::secrets::service::create",
        err(Debug, level = "debug")
    )]
    pub async fn create(&self, org: &str, endpoint: &str) -> Result<NewSecret, EndpointError> {
        let secret = NewSecret::generate();
        if !self.secrets.create(org, endpoint, &secret, MAX_SECRETS).await? {
            tracing::info!(endpoint = %endpoint, "webhooks: secret refused, the endpoint has the most it may");
            return Err(EndpointError::TooManySecrets);
        }
        tracing::info!(endpoint = %endpoint, secret = %secret.id, "webhooks: secret created");
        Ok(secret)
    }

    /// The secrets of `org`'s endpoint `endpoint`, without their values.
    #[tracing::instrument(
        skip_all,
        name = "webhooks.endpoints::secrets::service::list",
        err(Debug, level = "debug")
    )]
    pub async fn list(&self, org: &str, endpoint: &str) -> Result<Vec<EndpointSecret>, EndpointError> {
        Ok(self.secrets.list(org, endpoint).await?)
    }

    /// Delete `secret` of `org`'s endpoint `endpoint`, unless it is the endpoint's only one.
    #[tracing::instrument(
        skip_all,
        name = "webhooks.endpoints::secrets::service::delete",
        err(Debug, level = "debug")
    )]
    pub async fn delete(&self, org: &str, endpoint: &str, secret: &str) -> Result<(), EndpointError> {
        if !self.secrets.delete(org, endpoint, secret, 1).await? {
            tracing::info!(endpoint = %endpoint, secret = %secret, "webhooks: deleting the last secret refused");
            return Err(EndpointError::LastSecret);
        }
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
