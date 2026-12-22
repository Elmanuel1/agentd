//! A request's blocks counted by kind, for its log line.

use std::collections::BTreeMap;

use engine::model::Block;

/// How many blocks there are of each kind.
#[derive(Debug, Default)]
pub(crate) struct Kinds(BTreeMap<&'static str, usize>);

impl Kinds {
    pub(crate) fn count(&mut self, block: &Block) {
        *self.0.entry(kind(block)).or_default() += 1;
    }
}

impl<'a> FromIterator<&'a Block> for Kinds {
    fn from_iter<I: IntoIterator<Item = &'a Block>>(blocks: I) -> Self {
        let mut kinds = Self::default();
        blocks.into_iter().for_each(|block| kinds.count(block));
        kinds
    }
}

impl std::fmt::Display for Kinds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let counts: Vec<String> = self.0.iter().map(|(kind, n)| format!("{kind}={n}")).collect();
        f.write_str(&counts.join(" "))
    }
}

fn kind(block: &Block) -> &'static str {
    match block {
        Block::Text { .. } => "text",
        Block::ToolUse { .. } => "tool_use",
        Block::ToolResult { .. } => "tool_result",
        Block::Thinking { .. } => "thinking",
        Block::RedactedThinking { .. } => "redacted_thinking",
        Block::Compaction { .. } => "compaction",
    }
}
