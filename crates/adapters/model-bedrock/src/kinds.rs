//! A request's blocks counted by kind, for its log line.

use std::collections::BTreeMap;

use engine::model::Block;
use serde_json::Value;

/// How many blocks there are of each kind.
#[derive(Debug, Default)]
pub(crate) struct Kinds(BTreeMap<String, usize>);

impl Kinds {
    pub(crate) fn count(&mut self, block: &Block) {
        self.add(kind(block));
    }

    /// The blocks of a Messages API `body`, as they are sent.
    pub(crate) fn sent_in(body: &Value) -> Self {
        let mut kinds = Self::default();
        for block in list(body, "messages").iter().flat_map(|message| list(message, "content")) {
            kinds.add(block.get("type").and_then(Value::as_str).unwrap_or_default());
        }
        kinds
    }

    pub(crate) fn add(&mut self, kind: &str) {
        *self.0.entry(kind.to_owned()).or_default() += 1;
    }
}

impl std::fmt::Display for Kinds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let counts: Vec<String> = self.0.iter().map(|(kind, n)| format!("{kind}={n}")).collect();
        f.write_str(&counts.join(" "))
    }
}

fn list<'a>(of: &'a Value, field: &str) -> &'a [Value] {
    of.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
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
