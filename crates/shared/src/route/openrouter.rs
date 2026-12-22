//! The OpenAI-compatible provider (OpenRouter by default): `openrouter/<id>`.

use super::{CompactionMode, ModelRoute};
use crate::prices::{Lists, Price};

const PREFIX: &str = "openrouter/";

/// Ids sent to the OpenAI-compatible provider without their prefix.
#[derive(Debug, Clone, Copy)]
pub struct OpenRouterRoute;

impl ModelRoute for OpenRouterRoute {
    fn name(&self) -> &'static str {
        "openrouter"
    }

    fn label(&self) -> &'static str {
        "OpenAI-compatible"
    }

    fn telemetry_name(&self) -> &'static str {
        "openrouter"
    }

    fn api(&self, _: &str) -> &'static str {
        "chat_completions"
    }

    fn claims(&self, id: &str) -> bool {
        id.starts_with(PREFIX)
    }

    fn sent<'a>(&self, id: &'a str) -> &'a str {
        id.strip_prefix(PREFIX).unwrap_or(id)
    }

    fn accepts(&self, id: &str, lists: &Lists) -> bool {
        lists.openrouter.as_ref().is_none_or(|ids| ids.contains(self.sent(id)))
    }

    fn price(&self, _: &str, _: u64, _: &Lists) -> Option<Price> {
        None
    }

    fn reports_cost(&self) -> bool {
        true
    }

    fn compaction(&self, _: &str, _: &Lists) -> CompactionMode {
        CompactionMode::Handoff
    }

    fn anthropic_name<'a>(&self, _: &'a str) -> Option<&'a str> {
        None
    }
}
