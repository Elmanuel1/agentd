//! The ModelClient port: the LLM behind a trait, with a provider-neutral
//! conversation. Each client maps these types to its own wire format.

use serde::{Deserialize, Serialize};
use sessions::events::ModelUsage;
use shared::ports::BoxFuture;
use std::future::Future;
use std::time::Duration;

pub mod anthropic;
mod block;
pub mod budget;
mod error;
mod http;
mod limits;
mod list_cost;
pub mod list_reads;
pub mod openai;
pub mod openrouter_list;
pub mod price_feed;
pub mod retry;
pub mod router;
mod windows;

pub use block::{Block, compactions_as_text};
pub use error::{ErrorClass, ModelError, causes, retry_after};
pub use limits::{Limits, UNSTREAMED_MAX_TOKENS};
pub use router::{ModelRouter, ProviderConfig};
pub use shared::route::CompactionMode;

/// Who said a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The user side: messages, tool results, delegated replies.
    User,
    /// The model.
    Assistant,
}

/// One message in the conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Who said it.
    pub role: Role,
    /// Its blocks, in order.
    pub content: Vec<Block>,
}

/// A tool the model may call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelTool {
    /// Tool name.
    pub name: String,
    /// What it does, for the model.
    pub description: String,
    /// JSON schema of the input.
    pub input_schema: serde_json::Value,
}

/// A request to summarise the conversation instead of answering (CP-7, CP-8).
#[derive(Debug, Clone, PartialEq)]
pub struct Compact {
    /// Who writes the summary.
    pub mode: CompactionMode,
    /// What it must carry.
    pub instructions: String,
}

/// The thread's last model call, when it went to the model of the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviousCall {
    /// Every input token it reported, cached ones included.
    pub prompt_tokens: u64,
    /// How many of the thread's last two calls, newest first, were turns on
    /// that model: each one's last message is in the request. 0 after a
    /// compaction.
    pub turns: usize,
}

/// A completion request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelRequest {
    /// Model id: as the agent names it to the router, and as the provider
    /// names it to the provider's client.
    pub model: String,
    /// The agent's name, which no provider is sent; the in-process scripted
    /// model plays each agent its own script.
    pub agent: String,
    /// The person the call is for, as the provider is told: an opaque id.
    pub end_user: String,
    /// System prompt.
    pub system: String,
    /// Conversation.
    pub messages: Vec<Message>,
    /// Available tools.
    pub tools: Vec<ModelTool>,
    /// The output cap.
    pub max_tokens: u32,
    /// Reasoning effort (`low` … `max`), when the agent sets one.
    pub effort: Option<String>,
    /// Summarise the conversation instead of answering.
    pub compact: Option<Compact>,
    /// Send a signed compaction block as it came; otherwise its summary goes
    /// as the user's text.
    pub compaction_blocks: bool,
    /// The session has a budget, so a call no list prices is not made.
    pub budgeted: bool,
    /// The thread's last model call, for the cache points of a model that
    /// takes them.
    pub previous: Option<PreviousCall>,
    /// Ask for a readable summary of the model's thinking
    /// (`AGENTD_THINKING_DISPLAY=summarized`); otherwise the API's default.
    pub summarized_thinking: bool,
}

/// Why the model stopped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopKind {
    /// It finished its turn.
    #[default]
    EndTurn,
    /// It wants its tool calls run.
    ToolUse,
    /// It hit the output cap.
    MaxTokens,
    /// The conversation filled its context window.
    ContextFull,
    /// It summarised the conversation into a compaction block.
    Compaction,
}

/// A completion response.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelResponse {
    /// Text and tool calls, in order.
    pub content: Vec<Block>,
    /// Why it stopped.
    pub stop: StopKind,
    /// The provider's own word for why it stopped.
    #[serde(default)]
    pub finish: Option<String>,
    /// Token usage.
    pub usage: ModelUsage,
    /// The model reasoned before answering (reported as `agent.thinking`).
    #[serde(default)]
    pub thought: bool,
    /// Readable reasoning the provider returned beside its content, as an
    /// OpenAI-compatible `message.reasoning`; never sent back to a model.
    #[serde(default)]
    pub reasoning: Option<String>,
    /// The request's list cost in USD; `None` when its model has no list price.
    #[serde(default)]
    pub cost: Option<f64>,
}

impl ModelResponse {
    /// A response that only says `text`.
    pub fn text(text: impl Into<String>) -> Self {
        Self { content: vec![Block::text(text)], ..Self::default() }
    }

    /// The tool calls it asks for.
    pub fn tool_uses(&self) -> impl Iterator<Item = (&str, &str, &serde_json::Value)> {
        self.content.iter().filter_map(|b| match b {
            Block::ToolUse { id, name, input } => Some((id.as_str(), name.as_str(), input)),
            _ => None,
        })
    }

    /// The reply was cut off: at the output cap, or by a full context window.
    pub fn cut_off(&self) -> bool {
        matches!(self.stop, StopKind::MaxTokens | StopKind::ContextFull)
    }
}

/// The LLM port.
pub trait ModelClient: Send + Sync {
    /// One completion.
    fn complete(&self, req: ModelRequest) -> BoxFuture<'_, Result<ModelResponse, ModelError>>;
    /// The model's limits, from its provider's model list, or an error once `left` has passed.
    fn limits<'a>(&'a self, model: &'a str, left: Duration) -> BoxFuture<'a, Result<Limits, ModelError>>;
}

/// What an adapter implements to provide [`ModelClient`]; the methods are documented there.
pub trait NativeModelClient: Send + Sync {
    fn complete(&self, req: ModelRequest) -> impl Future<Output = Result<ModelResponse, ModelError>> + Send;
    fn limits(&self, model: &str, left: Duration) -> impl Future<Output = Result<Limits, ModelError>> + Send;
}

impl<T: NativeModelClient> ModelClient for T {
    fn complete(&self, req: ModelRequest) -> BoxFuture<'_, Result<ModelResponse, ModelError>> {
        Box::pin(NativeModelClient::complete(self, req))
    }
    fn limits<'a>(&'a self, model: &'a str, left: Duration) -> BoxFuture<'a, Result<Limits, ModelError>> {
        Box::pin(NativeModelClient::limits(self, model, left))
    }
}
