//! The Anthropic API: every id with no provider prefix.

use super::{CompactionMode, ModelRoute};
use crate::prices::{Lists, Price};

/// Ids sent to the Messages API as they are.
#[derive(Debug, Clone, Copy)]
pub struct AnthropicRoute;

/// The first Claude version agentd's Messages API body fits.
const OLDEST: (u32, u32) = (4, 5);

/// Whether `name` is `claude-<family>-<major>[-<minor>][-<YYYYMMDD>]` for
/// Claude 4.5 or later.
pub(super) fn served(name: &str) -> bool {
    let mut parts: Vec<&str> = name.split('-').collect();
    if parts.last().is_some_and(|date| date.len() == 8 && digits(date)) {
        parts.pop();
    }
    let (family, version) = match parts.as_slice() {
        ["claude", family, major] => (*family, (*major, "0")),
        ["claude", family, major, minor] => (*family, (*major, *minor)),
        _ => return false,
    };
    let number = |part: &str| part.parse::<u32>().ok().filter(|_| digits(part));
    !family.is_empty()
        && family.bytes().all(|b| b.is_ascii_lowercase())
        && number(version.0).zip(number(version.1)).is_some_and(|version| version >= OLDEST)
}

pub(super) fn digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
}

/// How the Anthropic model `name` compacts, as its `anthropic` entry says;
/// `unread` before the list is read.
pub(super) fn compaction(name: &str, lists: &Lists, unread: CompactionMode) -> CompactionMode {
    let Some(models) = &lists.models else { return unread };
    match models.anthropic(name).is_some_and(|listed| listed.compaction) {
        true => CompactionMode::Provider,
        false => CompactionMode::Handoff,
    }
}

impl ModelRoute for AnthropicRoute {
    fn name(&self) -> &'static str {
        "anthropic"
    }

    fn label(&self) -> &'static str {
        "Anthropic"
    }

    fn telemetry_name(&self) -> &'static str {
        "anthropic"
    }

    fn api(&self, _: &str) -> &'static str {
        "messages"
    }

    fn claims(&self, id: &str) -> bool {
        !id.contains('/')
    }

    fn sent<'a>(&self, id: &'a str) -> &'a str {
        id
    }

    fn accepts(&self, id: &str, lists: &Lists) -> bool {
        let listed = lists.models.as_ref().is_none_or(|m| m.anthropic(id).is_some_and(|l| l.chat));
        served(id) && listed
    }

    fn price(&self, id: &str, prompt_tokens: u64, lists: &Lists) -> Option<Price> {
        lists.models.as_ref()?.anthropic(id)?.price(prompt_tokens)
    }

    fn compaction(&self, id: &str, lists: &Lists) -> CompactionMode {
        compaction(id, lists, CompactionMode::Provider)
    }

    fn anthropic_name<'a>(&self, id: &'a str) -> Option<&'a str> {
        Some(id)
    }
}
