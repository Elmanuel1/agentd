//! What a response's headers say, read before the SDK parses its body: an
//! operation's output keeps none of them.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_sdk_bedrockruntime::config::interceptors::BeforeDeserializationInterceptorContextRef;
use aws_sdk_bedrockruntime::config::{ConfigBag, Intercept, RuntimeComponents};
use aws_sdk_bedrockruntime::error::BoxError;
use aws_smithy_runtime_api::client::orchestrator::HttpResponse;
use engine::model::retry_after;

/// A response's status, request id and wait.
#[derive(Debug, Clone, Default)]
pub(crate) struct Answered {
    pub(crate) status: Option<u16>,
    pub(crate) request_id: Option<String>,
    pub(crate) wait: Option<Duration>,
}

impl Answered {
    fn read(response: &HttpResponse) -> Self {
        let header = |name: &str| response.headers().get(name);
        let millis = header("x-amz-retry-after").and_then(|v| v.trim().parse().ok());
        let seconds = header("retry-after").and_then(retry_after);
        Self {
            status: Some(response.status().as_u16()),
            request_id: header("x-amzn-requestid").map(str::to_owned),
            wait: millis.map(Duration::from_millis).max(seconds),
        }
    }
}

/// Keeps the headers of one call's response.
#[derive(Debug, Clone, Default)]
pub(crate) struct Headers(Arc<Mutex<Answered>>);

impl Headers {
    /// What the response said; nothing when none came back.
    pub(crate) fn answered(&self) -> Answered {
        self.0.lock().map(|answered| answered.clone()).unwrap_or_default()
    }
}

impl Intercept for Headers {
    fn name(&self) -> &'static str {
        "agentd-response-headers"
    }

    fn read_before_deserialization(
        &self,
        context: &BeforeDeserializationInterceptorContextRef<'_>,
        _: &RuntimeComponents,
        _: &mut ConfigBag,
    ) -> Result<(), BoxError> {
        if let Ok(mut answered) = self.0.lock() {
            *answered = Answered::read(context.response());
        }
        Ok(())
    }
}
