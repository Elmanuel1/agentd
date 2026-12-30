//! LiteLLM's public model list (`model_prices_and_context_window.json`): one
//! object keyed by model id, each entry with its provider, mode, limits and
//! rates. Kept: the `anthropic` entries, and the `bedrock*` chat entries by
//! Bedrock id, with the deployment region's own entry apart.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::Price;
use super::rates::Rates;

/// What the list says of one model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Its context window in tokens, when the entry has one.
    pub window: Option<u64>,
    /// The most output tokens of one reply, when the entry has it.
    pub max_output: Option<u32>,
    /// It is a chat model.
    pub chat: bool,
    /// The provider compacts its conversations (`supports_anthropic_compaction`).
    pub compaction: bool,
    rates: Option<Rates>,
}

impl Listed {
    fn read(entry: &Map<String, Value>) -> Self {
        let tokens = |field: &str| entry.get(field).and_then(Value::as_u64);
        Self {
            window: tokens("max_input_tokens"),
            max_output: tokens("max_output_tokens").and_then(|n| u32::try_from(n).ok()),
            chat: entry.get("mode").and_then(Value::as_str) == Some("chat"),
            compaction: entry.get("supports_anthropic_compaction") == Some(&Value::Bool(true)),
            rates: Rates::read(entry),
        }
    }

    /// Its rates for a prompt of `prompt_tokens`; `None` when it is unpriced.
    #[must_use]
    pub fn price(&self, prompt_tokens: u64) -> Option<Price> {
        self.rates.as_ref().map(|r| r.at(prompt_tokens))
    }
}

/// The entries agentd reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Feed {
    anthropic: HashMap<String, Listed>,
    bedrock: HashMap<String, Listed>,
    /// The `bedrock/<region>/<id>` entries of the deployment's region, by id.
    regional: HashMap<String, Listed>,
}

impl Feed {
    /// Read `list` for a deployment whose Bedrock region is `region`.
    #[must_use]
    pub fn parse(list: &Value, region: Option<&str>) -> Self {
        let mut feed = Self::default();
        let mut prefixed = HashMap::new();
        for (key, entry) in list.as_object().into_iter().flatten() {
            let Some(entry) = entry.as_object() else { continue };
            let provider = entry.get("litellm_provider").and_then(Value::as_str).unwrap_or_default();
            if provider == "anthropic" {
                feed.anthropic.insert(key.clone(), Listed::read(entry));
                continue;
            }
            if !provider.starts_with("bedrock") || provider == "bedrock_mantle" {
                continue;
            }
            let listed = Listed::read(entry);
            if !listed.chat {
                continue;
            }
            match key.split('/').collect::<Vec<_>>().as_slice() {
                [id] => feed.bedrock.insert((*id).to_owned(), listed),
                ["bedrock", id] => prefixed.insert((*id).to_owned(), listed),
                ["bedrock", at, id] if region == Some(*at) => feed.regional.insert((*id).to_owned(), listed),
                _ => None,
            };
        }
        for (id, listed) in prefixed {
            feed.bedrock.entry(id).or_insert(listed);
        }
        feed
    }

    /// The Anthropic API's model `id`.
    #[must_use]
    pub fn anthropic(&self, id: &str) -> Option<&Listed> {
        self.anthropic.get(id)
    }

    /// Bedrock's model `id`, as the deployment's region serves it.
    #[must_use]
    pub fn bedrock(&self, id: &str) -> Option<&Listed> {
        self.regional.get(id).or_else(|| self.bedrock.get(id))
    }

    /// Whether the list prices no model agentd reads, as a list in another
    /// format does.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let mut all = self.anthropic.values().chain(self.bedrock.values()).chain(self.regional.values());
        all.all(|listed| listed.rates.is_none())
    }

    /// How many `anthropic` and `bedrock*` entries it holds.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        (self.anthropic.len(), self.bedrock.len() + self.regional.len())
    }
}

#[cfg(test)]
mod tests;
