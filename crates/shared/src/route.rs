//! The provider a model id names. Each provider is one [`ModelRoute`], and a
//! new provider is a new route: the catalog, the prices, the loop's router and
//! its compactions ask the route, and nothing else reads an id's prefix.

use std::fmt::Debug;

use crate::prices::{Lists, Price, lists};

mod anthropic;
mod bedrock;
mod openrouter;

pub use anthropic::AnthropicRoute;
pub use bedrock::{BedrockRoute, anthropic_name};
pub use openrouter::OpenRouterRoute;

/// How a model's conversation is compacted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionMode {
    /// The provider writes a signed summary block.
    Provider,
    /// The model answers a handoff prompt with a summary.
    Handoff,
}

impl CompactionMode {
    /// Its name in logs and metrics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Handoff => "handoff",
        }
    }
}

/// What differs by provider about a model id. Every `id` is the whole id, as
/// the agent names it.
pub trait ModelRoute: Debug + Send + Sync {
    /// Its name in the account-wide budget and the `provider` metric label.
    fn name(&self) -> &'static str;
    /// Its name in error messages.
    fn label(&self) -> &'static str;
    /// Its `gen_ai.provider.name`.
    fn telemetry_name(&self) -> &'static str;
    /// The API that serves `id`, for logs.
    fn api(&self, id: &str) -> &'static str;
    /// Whether `id` is this provider's.
    fn claims(&self, id: &str) -> bool;
    /// The id sent to the provider.
    fn sent<'a>(&self, id: &'a str) -> &'a str;
    /// Whether an agent may name `id`.
    fn accepts(&self, id: &str, lists: &Lists) -> bool;
    /// `id`'s list rates for a prompt of `prompt_tokens`; `None` when no list
    /// prices it, or its provider reports each call's cost itself.
    fn price(&self, id: &str, prompt_tokens: u64, lists: &Lists) -> Option<Price>;
    /// The provider reports each call's cost, so no list prices it.
    fn reports_cost(&self) -> bool {
        false
    }
    /// How `id`'s conversation compacts.
    fn compaction(&self, id: &str, lists: &Lists) -> CompactionMode;
    /// The Anthropic API's name for `id`, when it is an Anthropic model.
    fn anthropic_name<'a>(&self, id: &'a str) -> Option<&'a str>;
}

/// Every route, in the order they are asked.
static ROUTES: [&dyn ModelRoute; 3] = [&BedrockRoute, &OpenRouterRoute, &AnthropicRoute];

/// The route that claims `id`.
#[must_use]
pub fn route(id: &str) -> Option<&'static dyn ModelRoute> {
    ROUTES.into_iter().find(|r| r.claims(id))
}

/// Whether a budgeted session can run `id`: its provider reports each call's
/// cost, or a list prices it.
#[must_use]
pub fn budgetable(id: &str) -> bool {
    route(id).is_some_and(|r| r.reports_cost() || r.price(id, 0, &lists()).is_some())
}

#[cfg(test)]
mod tests;
