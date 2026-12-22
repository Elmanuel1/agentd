//! The model lists this process reads: LiteLLM's ([`Feed`]), which gives the
//! Anthropic API's and Bedrock's models their prices and Bedrock's their
//! limits, and the ids the OpenAI-compatible provider serves. Every request
//! agentd sends uses the 5-minute cache and standard speed, so those are the
//! only rates kept.

use std::collections::HashSet;
use std::sync::{Arc, RwLock};

mod feed;
mod rates;
pub mod reads;

pub use feed::{Feed, Listed};
pub use rates::Price;

/// The lists last read; `None` before a list's first read.
#[derive(Debug, Clone, Default)]
pub struct Lists {
    /// LiteLLM's model list.
    pub models: Option<Arc<Feed>>,
    /// The model ids the OpenAI-compatible provider lists.
    pub openrouter: Option<Arc<HashSet<String>>>,
}

/// Reference data every replica reads for itself, like the metrics global, so
/// it is not threaded through each caller.
static CURRENT: RwLock<Lists> = RwLock::new(Lists { models: None, openrouter: None });

/// The lists as last read.
#[must_use]
pub fn lists() -> Lists {
    CURRENT.read().map(|l| l.clone()).unwrap_or_default()
}

/// Answer every later lookup from `feed`.
pub fn install(feed: Feed) {
    if let Ok(mut current) = CURRENT.write() {
        current.models = Some(Arc::new(feed));
    }
}

/// Accept `ids` from the OpenAI-compatible provider from now on.
pub fn install_openrouter(ids: HashSet<String>) {
    if let Ok(mut current) = CURRENT.write() {
        current.openrouter = Some(Arc::new(ids));
    }
}
