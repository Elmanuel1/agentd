//! Where a request marks its prefix for Bedrock's prompt cache: only on the
//! Amazon families Bedrock documents explicit cache points for.

use aws_sdk_bedrockruntime::types::{CachePointBlock, CachePointType};
use engine::model::{ModelError, ModelRequest, Role};

use super::unbuildable;

/// Nova caches at most this many tokens of a prefix.
const NOVA_PREFIX: u64 = 20_000;

/// The places a request carries a cache point.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct CachePoints {
    /// After the system prompt.
    pub(super) system: bool,
    /// After the last tool.
    pub(super) tools: bool,
    /// After each of these messages, by its place in the request's own list.
    pub(super) messages: Vec<usize>,
}

/// Whether the Bedrock id `id` names a model of `family` (`amazon.nova`),
/// with or without a profile prefix.
pub(super) fn is_family(id: &str, family: &str) -> bool {
    id.starts_with(family) || id.split_once('.').is_some_and(|(_, model)| model.starts_with(family))
}

impl CachePoints {
    pub(super) fn of(req: &ModelRequest) -> Self {
        if is_family(&req.model, "amazon.ergo") {
            return Self { system: true, tools: true, messages: Vec::new() };
        }
        // Every point's prefix is at most the previous call's prompt, which
        // Bedrock has counted: under the limit then, it is under it now.
        let previous = req.previous.filter(|p| p.prompt_tokens < NOVA_PREFIX);
        let Some(previous) = previous.filter(|_| is_family(&req.model, "amazon.nova")) else {
            return Self::default();
        };
        let replies = req.messages.iter().enumerate().rev().filter(|(_, m)| m.role == Role::Assistant);
        let sent_last = replies.take(previous.turns).filter_map(|(at, _)| at.checked_sub(1));
        Self { system: true, tools: false, messages: sent_last.collect() }
    }
}

/// A cache point, with the model's own lifetime.
pub(super) fn point() -> Result<CachePointBlock, ModelError> {
    CachePointBlock::builder().r#type(CachePointType::Default).build().map_err(unbuildable)
}
