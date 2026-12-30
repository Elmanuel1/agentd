//! A model's limits, and the output cap they allow a request.

/// The output cap a request gets when nothing sets one: model requests are
/// not streamed, and a longer unstreamed response risks the HTTP timeout
/// (the Messages API's SDKs require streaming past about 21,000 tokens).
pub const UNSTREAMED_MAX_TOKENS: u32 = 16_000;

/// A model's limits, from its provider's model list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Its context window in tokens.
    pub window: u64,
    /// The most output tokens one response may have, when the list gives it.
    pub max_output: Option<u32>,
}

impl Limits {
    /// The output cap of a request: `set` (`AGENTD_MAX_OUTPUT_TOKENS`) when
    /// given, else [`UNSTREAMED_MAX_TOKENS`]; never above the model's own
    /// maximum, which the provider would refuse.
    pub fn max_tokens(&self, set: Option<u32>) -> u32 {
        let want = set.unwrap_or(UNSTREAMED_MAX_TOKENS);
        self.max_output.map_or(want, |max| want.min(max))
    }
}
