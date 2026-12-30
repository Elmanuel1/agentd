//! What each way a Bedrock call can fail means for the loop, by the SDK's
//! error code rather than the status, and the one log line it leaves.

use std::error::Error;

use aws_common::role_refusal;
use aws_sdk_bedrockruntime::error::{ProvideErrorMetadata, SdkError};
use aws_smithy_runtime_api::client::orchestrator::HttpResponse;
use engine::model::{ErrorClass, ModelError, causes};

use crate::answered::{Answered, Headers};

/// The error codes another attempt can get past.
const RETRYABLE: [&str; 12] = [
    "ThrottlingException",
    "ModelNotReadyException",
    "ServiceQuotaExceededException",
    "ModelTimeoutException",
    "InternalServerException",
    "ServiceUnavailableException",
    "ExpiredTokenException",
    "RequestTimeoutException",
    "overloaded_error",
    "RequestTimeTooSkewed",
    "RequestExpired",
    "RequestInTheFuture",
];

/// The error codes an operator must act on: access, credentials or opt-in.
const OPERATOR: [&str; 8] = [
    "AccessDeniedException",
    "UnrecognizedClientException",
    "InvalidClientTokenId",
    "InvalidSignatureException",
    "NotAuthorized",
    "OptInRequired",
    "FTUFormNotFilled",
    ROLE_REFUSED,
];

const ROLE_REFUSED: &str = "assume_role_failed";

/// One attempt at a call, for the errors it ends in and their log lines.
#[derive(Debug, Clone)]
pub(crate) struct Attempt<'a> {
    pub(crate) model: &'a str,
    pub(crate) api: &'static str,
    pub(crate) headers: Headers,
}

impl<'a> Attempt<'a> {
    pub(crate) fn new(model: &'a str, api: &'static str) -> Self {
        Self { model, api, headers: Headers::default() }
    }

    /// The error the SDK's `error` is, logged.
    pub(crate) fn failed<E>(&self, error: &SdkError<E, HttpResponse>) -> ModelError
    where
        E: ProvideErrorMetadata + Error + 'static,
    {
        let answered = self.headers.answered();
        let (mapped, detail) = map(error, &answered);
        self.log(&mapped, &detail, &answered);
        ModelError { logged: true, ..mapped }
    }

    /// `error`, which agentd raises about a request it cannot build or a
    /// reply it cannot use, logged.
    pub(crate) fn unusable(&self, error: ModelError) -> ModelError {
        let answered = self.headers.answered();
        let error = match error.class {
            ErrorClass::Retryable => error.wait(answered.wait),
            ErrorClass::Fatal => error,
        };
        self.log(&error, &error.for_log(), &answered);
        ModelError { logged: true, ..error }
    }

    /// The line can hold the model's reply, so its target ends in `::reply`, which telemetry keeps off spans.
    fn log(&self, e: &ModelError, detail: &str, answered: &Answered) {
        let wait_ms = e.after.map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let request_id = answered.request_id.as_deref();
        macro_rules! line {
            ($level:ident) => {
                tracing::$level!(
                    target: "model_bedrock::reply",
                    model = self.model,
                    api = self.api,
                    code = e.kind.as_str(),
                    status = answered.status,
                    request_id,
                    error = detail,
                    class = e.class.as_str(),
                    wait_ms,
                    "bedrock: a model call failed"
                )
            };
        }
        match (OPERATOR.contains(&e.kind.as_str()), e.class) {
            (true, _) => line!(error),
            (false, ErrorClass::Retryable) => line!(warn),
            (false, ErrorClass::Fatal) => line!(info),
        }
    }
}

/// The model error, and what the provider said for the log: its message, or
/// the whole body when the SDK finds no message in it.
fn map<E>(error: &SdkError<E, HttpResponse>, answered: &Answered) -> (ModelError, String)
where
    E: ProvideErrorMetadata + Error + 'static,
{
    let status = answered.status.unwrap_or_default();
    match error {
        SdkError::ServiceError(context) => {
            let meta = context.err();
            let said =
                |absent: &str| meta.message().map_or_else(|| with_body(absent, context.raw()), str::to_owned);
            let Some(code) = meta.code() else {
                let absent = "the response has no error code";
                let message = meta.message().unwrap_or(absent);
                let error = ModelError::from_status(status, message, answered.wait);
                return (ModelError { kind: "ServiceError".into(), ..error }, said(absent));
            };
            let absent = "the response has no message";
            let message = format!("{status}: {code}: {}", meta.message().unwrap_or(absent));
            let detail = said(absent);
            let mapped = match RETRYABLE.contains(&code) {
                true => ModelError::retryable(code, message).wait(answered.wait),
                false => ModelError::fatal(code, message),
            };
            (mapped, detail)
        }
        SdkError::ConstructionFailure(_) => {
            let detail = causes(error);
            (ModelError::fatal("ConstructionFailure", detail.clone()), detail)
        }
        _ => {
            let refusal = role_refusal(error);
            let (kind, detail) = match (refusal, error) {
                (Some(refused), _) => (ROLE_REFUSED, format!("{}: {}", refused.code, refused.message)),
                (None, SdkError::TimeoutError(_)) => ("TimeoutError", causes(error)),
                (None, SdkError::ResponseError(e)) => {
                    let said = causes(error);
                    let detail = with_body(&said, e.raw());
                    return (ModelError::retryable("ResponseError", said).wait(answered.wait), detail);
                }
                (None, _) => ("DispatchFailure", causes(error)),
            };
            (ModelError::retryable(kind, detail.clone()).wait(answered.wait), detail)
        }
    }
}

/// `said`, then the body of `response` when it has one.
fn with_body(said: &str, response: &HttpResponse) -> String {
    match response.body().bytes().filter(|body| !body.is_empty()) {
        Some(body) => format!("{said}: {}", String::from_utf8_lossy(body)),
        None => said.to_owned(),
    }
}

#[cfg(test)]
mod tests;
