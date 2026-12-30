//! Sends each request to the client of the provider its model id names
//! ([`shared::route`]), and prices the calls whose provider reports no cost.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;
use shared::prices::{Lists, lists, reads};
use shared::route::{AnthropicRoute, BedrockRoute, ModelRoute, OpenRouterRoute, route};

use super::anthropic::AnthropicModel;
use super::list_cost;
use super::openai::OpenAiCompatModel;
use super::{Limits, ModelClient, ModelError, ModelRequest, ModelResponse, NativeModelClient};

/// The providers config enables with a key. Its `Debug` leaves the keys out.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProviderConfig {
    /// `(api key, base url)` for the Messages API.
    pub anthropic: Option<(String, String)>,
    /// `(api key, base url)` for an OpenAI-compatible endpoint.
    pub openai_compat: Option<(String, String)>,
}

impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("anthropic", &self.anthropic.as_ref().map(|(_, url)| url))
            .field("openai_compat", &self.openai_compat.as_ref().map(|(_, url)| url))
            .finish()
    }
}

/// One client per enabled provider.
#[derive(Clone, Default)]
pub struct ModelRouter {
    clients: Vec<(&'static dyn ModelRoute, Arc<dyn ModelClient>)>,
}

impl std::fmt::Debug for ModelRouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.clients.iter().map(|(route, _)| route.name())).finish()
    }
}

impl ModelRouter {
    /// Build the clients `config` enables.
    pub fn from_config(config: &ProviderConfig) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(600))
            .build()
            .map_err(|e| e.to_string())?;
        let mut router = Self::default();
        if let Some((key, url)) = &config.anthropic {
            let client = Cached::new(AnthropicModel::new(http.clone(), key, url));
            router.clients.push((&AnthropicRoute, Arc::new(client)));
        }
        if let Some((key, url)) = &config.openai_compat {
            let client = Cached::new(OpenAiCompatModel::new(http, key, url));
            router.clients.push((&OpenRouterRoute, Arc::new(client)));
        }
        Ok(router)
    }

    /// The router with Amazon Bedrock served by `client`.
    #[must_use]
    pub fn with_bedrock(mut self, client: Arc<dyn ModelClient>) -> Self {
        self.clients.push((&BedrockRoute, client));
        self
    }

    fn pick(&self, model: &str) -> Result<(&'static dyn ModelRoute, &dyn ModelClient), ModelError> {
        let Some(route) = route(model) else {
            return Err(ModelError::fatal("unknown_provider", format!("no provider serves model `{model}`")));
        };
        let enabled = self.clients.iter().find(|(r, _)| r.name() == route.name());
        enabled.map(|(_, client)| (route, client.as_ref())).ok_or_else(|| {
            let message = format!("no {} provider is configured for model `{model}`", route.label());
            ModelError::fatal("not_configured", message)
        })
    }
}

/// Refuse a budgeted call that no list prices: for good when the list lacks
/// `model`, until the next read when none has been read.
fn priced(route: &dyn ModelRoute, model: &str, lists: &Lists) -> Result<(), ModelError> {
    if route.reports_cost() || route.price(model, 0, lists).is_some() {
        return Ok(());
    }
    Err(match &lists.models {
        Some(_) => ModelError::fatal("unpriced", format!("no list price is available for model `{model}`")),
        None => {
            let message = format!("the model list that prices model `{model}` has not been read yet");
            ModelError::retryable("unpriced", message).wait(Some(reads::next()))
        }
    })
}

impl NativeModelClient for ModelRouter {
    #[tracing::instrument(skip_all, name = "engine.model::router::complete", err(Debug, level = "debug"))]
    async fn complete(&self, mut req: ModelRequest) -> Result<ModelResponse, ModelError> {
        let model = req.model.clone();
        let (route, client) = self.pick(&model)?;
        if req.budgeted && !route.reports_cost() && lists().models.is_none() {
            reads::due().await;
        }
        let admitted = lists();
        if req.budgeted {
            priced(route, &model, &admitted)?;
        }
        req.model = route.sent(&model).to_owned();
        let reply = client.complete(req).await?;
        if route.reports_cost() {
            return Ok(reply);
        }
        // The list the call was admitted on prices it, even when a newer one dropped the model meanwhile.
        let of = |lists: &Lists| list_cost::of(route, &model, &reply.usage, lists);
        let cost = of(&admitted).or_else(|| of(&lists()));
        Ok(ModelResponse { cost, ..reply })
    }

    #[tracing::instrument(skip_all, name = "engine.model::router::limits", err(Debug, level = "debug"))]
    async fn limits(&self, model: &str) -> Result<Limits, ModelError> {
        let (route, client) = self.pick(model)?;
        client.limits(route.sent(model)).await
    }
}

/// A client whose provider's limits are read once per process: a model's
/// never change there.
struct Cached<C> {
    client: C,
    limits: RwLock<HashMap<String, Limits>>,
}

impl<C> Cached<C> {
    fn new(client: C) -> Self {
        Self { client, limits: RwLock::default() }
    }
}

impl<C: NativeModelClient> NativeModelClient for Cached<C> {
    #[tracing::instrument(skip_all, name = "engine.model::router::complete", err(Debug, level = "debug"))]
    async fn complete(&self, req: ModelRequest) -> Result<ModelResponse, ModelError> {
        NativeModelClient::complete(&self.client, req).await
    }

    #[tracing::instrument(skip_all, name = "engine.model::router::limits", err(Debug, level = "debug"))]
    async fn limits(&self, model: &str) -> Result<Limits, ModelError> {
        if let Some(limits) = self.limits.read().get(model) {
            return Ok(*limits);
        }
        let limits = NativeModelClient::limits(&self.client, model).await?;
        self.limits.write().insert(model.to_owned(), limits);
        Ok(limits)
    }
}

#[cfg(test)]
mod tests;
