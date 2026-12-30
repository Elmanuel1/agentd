//! Amazon Bedrock: `bedrock/<model or inference profile id>`.

use super::anthropic::{compaction, digits, served};
use super::{CompactionMode, ModelRoute};
use crate::prices::{Lists, Price};

const PREFIX: &str = "bedrock/";

/// Ids sent to Bedrock without their prefix.
#[derive(Debug, Clone, Copy)]
pub struct BedrockRoute;

/// The Anthropic API's name for the Bedrock id `id`: without its profile
/// prefix, `anthropic.` and its `-v<N>[:<M>]` suffix. `None` for another
/// vendor's model.
#[must_use]
pub fn anthropic_name(id: &str) -> Option<&str> {
    let model = id
        .strip_prefix("anthropic.")
        .or_else(|| id.split_once('.').and_then(|(_, rest)| rest.strip_prefix("anthropic.")))?;
    let versioned = |suffix: &str| match suffix.split_once(':') {
        Some((version, minor)) => digits(version) && digits(minor),
        None => digits(suffix),
    };
    Some(match model.rsplit_once("-v") {
        Some((name, suffix)) if versioned(suffix) => name,
        _ => model,
    })
}

/// A `claude` id that names no vendor: Bedrock serves Claude only as
/// `anthropic.claude-…`.
fn unnamed_claude(id: &str) -> bool {
    id.starts_with("claude") || id.split_once('.').is_some_and(|(_, model)| model.starts_with("claude"))
}

impl ModelRoute for BedrockRoute {
    fn name(&self) -> &'static str {
        "bedrock"
    }

    fn label(&self) -> &'static str {
        "Amazon Bedrock"
    }

    fn telemetry_name(&self) -> &'static str {
        "aws.bedrock"
    }

    fn api(&self, id: &str) -> &'static str {
        match self.anthropic_name(id) {
            Some(_) => "invoke",
            None => "converse",
        }
    }

    fn claims(&self, id: &str) -> bool {
        id.starts_with(PREFIX)
    }

    fn sent<'a>(&self, id: &'a str) -> &'a str {
        id.strip_prefix(PREFIX).unwrap_or(id)
    }

    fn accepts(&self, id: &str, lists: &Lists) -> bool {
        let id = self.sent(id);
        let named = match anthropic_name(id) {
            Some(name) => served(name),
            None => !unnamed_claude(id),
        };
        let listed =
            lists.models.as_ref().is_none_or(|m| m.bedrock(id).is_some_and(|listed| listed.window.is_some()));
        named && !id.is_empty() && !id.contains('/') && listed
    }

    fn price(&self, id: &str, prompt_tokens: u64, lists: &Lists) -> Option<Price> {
        lists.models.as_ref()?.bedrock(self.sent(id))?.price(prompt_tokens)
    }

    fn compaction(&self, id: &str, lists: &Lists) -> CompactionMode {
        match self.anthropic_name(id) {
            Some(name) => compaction(name, lists, CompactionMode::Handoff),
            None => CompactionMode::Handoff,
        }
    }

    fn anthropic_name<'a>(&self, id: &'a str) -> Option<&'a str> {
        anthropic_name(self.sent(id))
    }
}
