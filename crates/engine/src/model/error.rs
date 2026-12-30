//! What a failed model call says: whether to try again, how soon, and the
//! error's name for logs and telemetry.

use std::time::Duration;

/// Whether another attempt can succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    /// Worth retrying: rate limits, overload, 5xx, transport.
    Retryable,
    /// Not worth retrying: bad request, auth, unknown model.
    Fatal,
}

impl ErrorClass {
    /// Its name in logs and metrics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Retryable => "retryable",
            Self::Fatal => "fatal",
        }
    }
}

/// An error from the model backend.
#[derive(Clone, PartialEq, Eq)]
pub struct ModelError {
    /// Whether another attempt can succeed.
    pub class: ErrorClass,
    /// `error.type`: the provider's error code or HTTP status, or agentd's
    /// own name for a failure with neither.
    pub kind: String,
    /// What went wrong.
    pub message: String,
    /// Try again no sooner than this.
    pub after: Option<Duration>,
    /// The reply behind it, for the log alone: a client that reads the
    /// session's error never gets it.
    pub reply: Option<String>,
    /// The provider's client has logged it, with more than the retry layer knows.
    pub logged: bool,
}

// A span records an error's `Debug`, and spans carry no model output: the reply is left out.
impl std::fmt::Debug for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelError")
            .field("class", &self.class)
            .field("kind", &self.kind)
            .field("message", &self.message)
            .field("after", &self.after)
            .field("logged", &self.logged)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.class, self.after) {
            (ErrorClass::Fatal, _) => write!(f, "model call failed: {}", self.message),
            (ErrorClass::Retryable, None) => write!(f, "model call failed (retryable): {}", self.message),
            (ErrorClass::Retryable, Some(after)) => {
                write!(f, "model call failed (retry after {after:?}): {}", self.message)
            }
        }
    }
}

impl std::error::Error for ModelError {}

impl ModelError {
    /// An error another attempt can get past.
    pub fn retryable(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            class: ErrorClass::Retryable,
            kind: kind.into(),
            message: message.into(),
            after: None,
            reply: None,
            logged: false,
        }
    }

    /// An error no other attempt gets past.
    pub fn fatal(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self { class: ErrorClass::Fatal, ..Self::retryable(kind, message) }
    }

    /// The same error, tried again no sooner than `after`.
    #[must_use]
    pub fn wait(self, after: Option<Duration>) -> Self {
        Self { after, ..self }
    }

    /// The same error, with the reply it is about for the log.
    #[must_use]
    pub fn about(self, reply: &str) -> Self {
        Self { reply: Some(reply.to_owned()), ..self }
    }

    /// What a log line says of it: the message, and the reply behind it.
    #[must_use]
    pub fn for_log(&self) -> String {
        match &self.reply {
            Some(reply) => format!("{}: {reply}", self.message),
            None => self.message.clone(),
        }
    }

    /// Classify an HTTP status from a provider, with its `retry-after`
    /// seconds when it sent them.
    pub fn from_status(status: u16, body: &str, retry_after: Option<Duration>) -> Self {
        let message = format!("{status}: {body}");
        let retryable = status == 408 || status == 409 || status == 429 || status >= 500;
        match retryable {
            true => Self::retryable(status.to_string(), message).wait(retry_after),
            false => Self::fatal(status.to_string(), message),
        }
    }

    /// The provider refused the request itself, as it does for a field the
    /// model does not take.
    #[must_use]
    pub fn refuses_request(&self) -> bool {
        self.kind == "ValidationException"
            || (self.kind == "400" && self.message.contains("invalid_request_error"))
    }
}

/// `error` and what caused it, in words: an HTTP client's own text names only
/// the URL, and its causes say why.
#[must_use]
pub fn causes(error: &(dyn std::error::Error + 'static)) -> String {
    let causes = std::iter::successors(Some(error), |&e| e.source());
    causes.map(ToString::to_string).collect::<Vec<_>>().join(": ")
}

/// Read a `retry-after` value as seconds.
#[must_use]
pub fn retry_after(value: &str) -> Option<Duration> {
    let secs = value.trim().parse::<f64>().ok()?;
    Duration::try_from_secs_f64(secs).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_leaves_the_reply_out_and_the_log_keeps_it() {
        let error = ModelError::retryable("parse_error", "not JSON").about("the model said this");
        assert!(!format!("{error:?}").contains("the model said this"));
        assert!(error.for_log().contains("the model said this"));
    }
}
