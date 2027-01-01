//! The rules of endpoints: where one may point, and that only its organization reaches it.

use std::net::IpAddr;
use std::sync::Arc;

use shared::charset::is_id_charset;
use shared::{Id, Timestamp};

use super::MAX_SECRETS;
use super::secrets::NewSecret;
use super::store::{StoreError, WebhookEndpointsStore};
use super::types::{EndpointResource, WebhookEndpoint};

/// Why an endpoint or secret operation was refused.
#[derive(Clone, thiserror::Error)]
pub enum EndpointError {
    /// The URL is not one deliveries may be posted to.
    #[error("{0}")]
    InvalidUrl(String),
    /// A requested id outside the id charset.
    #[error("{0} is not in the id charset")]
    InvalidId(String),
    /// The endpoint has [`MAX_SECRETS`] secrets already.
    #[error("an endpoint has at most {MAX_SECRETS} secrets: delete one first")]
    TooManySecrets,
    /// The secret is the endpoint's only one.
    #[error("an endpoint keeps at least one secret: add another first, or disable or delete the endpoint")]
    LastSecret,
    /// What the store said.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// A refusal's kind alone: its text can quote the caller, and this is what a log line gets.
impl std::fmt::Debug for EndpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidUrl(_) => "InvalidUrl",
            Self::InvalidId(_) => "InvalidId",
            Self::TooManySecrets => "TooManySecrets",
            Self::LastSecret => "LastSecret",
            Self::Store(StoreError::Exists(_)) => "Store(Exists)",
            Self::Store(StoreError::NotFound(_)) => "Store(NotFound)",
            Self::Store(StoreError::Backend(e)) => return write!(f, "Store(Backend({e:?}))"),
        })
    }
}

/// Making, listing, disabling and deleting an organization's endpoints.
#[derive(Clone)]
pub struct WebhookEndpoints {
    store: Arc<dyn WebhookEndpointsStore>,
}

impl WebhookEndpoints {
    /// Over `store`.
    pub fn new(store: Arc<dyn WebhookEndpointsStore>) -> Self {
        Self { store }
    }

    /// A new endpoint of `org` posting to `url`, with the id `id` or a generated `whep_…` one, and its first
    /// secret: the only time the secret's value is returned.
    #[tracing::instrument(
        skip_all,
        name = "webhooks.endpoints::service::create",
        err(Debug, level = "debug")
    )]
    pub async fn create(
        &self,
        org: &str,
        url: &str,
        id: Option<&str>,
    ) -> Result<(WebhookEndpoint, NewSecret), EndpointError> {
        check_url(url)?;
        let id = match id {
            Some(raw) if is_id_charset(raw) => raw.to_owned(),
            Some(raw) => return Err(EndpointError::InvalidId(raw.to_owned())),
            None => Id::<EndpointResource>::generate().as_str().to_owned(),
        };
        let endpoint = WebhookEndpoint {
            id,
            organization_id: org.to_owned(),
            url: url.to_owned(),
            enabled: true,
            created_at: Timestamp::now(),
        };
        let secret = NewSecret::generate();
        self.store.create(&endpoint, &secret).await?;
        tracing::info!(endpoint = %endpoint.id, organization = %org, "webhooks: endpoint created");
        Ok((endpoint, secret))
    }

    /// `org`'s endpoints.
    #[tracing::instrument(skip_all, name = "webhooks.endpoints::service::list", err(Debug, level = "debug"))]
    pub async fn list(&self, org: &str) -> Result<Vec<WebhookEndpoint>, EndpointError> {
        Ok(self.store.list(org).await?)
    }

    /// `org`'s endpoint `id`.
    #[tracing::instrument(skip_all, name = "webhooks.endpoints::service::get", err(Debug, level = "debug"))]
    pub async fn get(&self, org: &str, id: &str) -> Result<WebhookEndpoint, EndpointError> {
        Ok(self.store.get(org, id).await?)
    }

    /// Stop or restart events to `org`'s endpoint `id`; once it commits, its queued deliveries
    /// are dropped.
    #[tracing::instrument(
        skip_all,
        name = "webhooks.endpoints::service::set_enabled",
        err(Debug, level = "debug")
    )]
    pub async fn set_enabled(&self, org: &str, id: &str, enabled: bool) -> Result<(), EndpointError> {
        self.store.set_enabled(org, id, enabled).await?;
        tracing::info!(endpoint = %id, organization = %org, enabled, "webhooks: endpoint changed");
        Ok(())
    }

    /// Delete `org`'s endpoint `id` with its secrets and its deliveries not yet sent.
    #[tracing::instrument(
        skip_all,
        name = "webhooks.endpoints::service::delete",
        err(Debug, level = "debug")
    )]
    pub async fn delete(&self, org: &str, id: &str) -> Result<(), EndpointError> {
        self.store.delete(org, id).await?;
        tracing::info!(endpoint = %id, organization = %org, "webhooks: endpoint deleted");
        Ok(())
    }
}

/// `https`, and not an address agentd's network guard would refuse anyway: the guard still checks every
/// connection, since a name's address can change after this.
fn check_url(raw: &str) -> Result<(), EndpointError> {
    let invalid = |why: &str| EndpointError::InvalidUrl(format!("{raw}: {why}"));
    let url = reqwest::Url::parse(raw).map_err(|e| invalid(&e.to_string()))?;
    if url.scheme() != "https" {
        return Err(invalid("deliveries are posted over https only"));
    }
    let host = url.host_str().ok_or_else(|| invalid("no host"))?;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let local = bare.eq_ignore_ascii_case("localhost") || bare.to_ascii_lowercase().ends_with(".localhost");
    let internal = bare.parse::<IpAddr>().is_ok_and(shared::net::internal);
    match local || internal {
        true => Err(invalid("an internal address")),
        false => Ok(()),
    }
}

impl std::fmt::Debug for WebhookEndpoints {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookEndpoints").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
