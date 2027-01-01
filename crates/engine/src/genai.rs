//! Each model call as OpenTelemetry's GenAI conventions describe a client
//! inference: one `chat {model}` span, one duration sample and its tokens,
//! retries included. No prompt, message or reply reaches any of them.

use std::sync::OnceLock;
use std::time::Instant;

use opentelemetry::metrics::{Counter, Histogram};
use opentelemetry::trace::Status;
use opentelemetry::{Array, KeyValue, StringValue, Value};
use shared::route::route;
use tracing::Span;
use tracing_opentelemetry::OpenTelemetrySpanExt;

use crate::model::{ModelError, ModelResponse};

const PROVIDER: &str = "gen_ai.provider.name";
const ERROR: &str = "error.type";
/// `error.type` of a call an interrupt dropped, which agentd was asked to do: its span is not failed.
const CANCELLED: &str = "cancelled";

/// The duration buckets the conventions give, in seconds.
const SECONDS: [f64; 12] = [0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0];

struct Instruments {
    duration: Histogram<f64>,
    input_tokens: Counter<u64>,
    output_tokens: Counter<u64>,
    attempt_errors: Counter<u64>,
}

fn instruments() -> &'static Instruments {
    static ONCE: OnceLock<Instruments> = OnceLock::new();
    ONCE.get_or_init(|| {
        let m = opentelemetry::global::meter("agentd");
        let tokens = |name: &'static str, what: &'static str| {
            m.u64_counter(name).with_unit("{token}").with_description(what).build()
        };
        Instruments {
            duration: m
                .f64_histogram("gen_ai.client.inference.duration")
                .with_unit("s")
                .with_description("One model call, its retries included")
                .with_boundaries(SECONDS.to_vec())
                .build(),
            input_tokens: tokens(
                "gen_ai.client.inference.usage.input_tokens",
                "Input tokens of model calls, cached ones included",
            ),
            output_tokens: tokens(
                "gen_ai.client.inference.usage.output_tokens",
                "Output tokens of model calls",
            ),
            attempt_errors: m
                .u64_counter("agentd.model.attempt_errors")
                .with_description("Failed attempts of model calls, by provider, error and class")
                .build(),
        }
    })
}

/// A model call under way. Dropped before it [ends](Self::end), as an
/// interrupt drops it, it is recorded as cancelled.
pub(crate) struct Call {
    span: Span,
    started: Instant,
    provider: &'static str,
    /// The id sent to the provider.
    model: String,
    /// `error.type`; `None` once the call has succeeded.
    error: Option<String>,
}

impl Call {
    /// A call to the model an agent names `id`.
    pub(crate) fn start(id: &str) -> Self {
        let route = route(id);
        let model = route.map_or(id, |r| r.sent(id)).to_owned();
        let provider = route.map_or("unknown", |r| r.telemetry_name());
        let span =
            tracing::info_span!("model_call", otel.name = %format!("chat {model}"), otel.kind = "client");
        span.set_attribute("gen_ai.operation.name", "chat");
        span.set_attribute(PROVIDER, provider);
        span.set_attribute("gen_ai.request.model", model.clone());
        Self { span, started: Instant::now(), provider, model, error: Some(CANCELLED.into()) }
    }

    /// The span the call runs in.
    pub(crate) fn span(&self) -> Span {
        self.span.clone()
    }

    /// One attempt failed.
    pub(crate) fn attempt_failed(&self, e: &ModelError) {
        let attributes = [
            KeyValue::new(PROVIDER, self.provider),
            KeyValue::new(ERROR, e.kind.clone()),
            KeyValue::new("class", e.class.as_str()),
        ];
        instruments().attempt_errors.add(1, &attributes);
    }

    /// The call ended with `answer`.
    pub(crate) fn end(mut self, answer: &Result<ModelResponse, ModelError>) {
        let reply = match answer {
            Ok(reply) => reply,
            Err(e) => {
                self.error = Some(e.kind.clone());
                return;
            }
        };
        self.error = None;
        let u = &reply.usage;
        let input = u.input_tokens + u.cache_read_input_tokens + u.cache_creation_input_tokens;
        let tokens = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        self.span.set_attribute("gen_ai.usage.input_tokens", tokens(input));
        self.span.set_attribute("gen_ai.usage.output_tokens", tokens(u.output_tokens));
        if let Some(finish) = &reply.finish {
            let reasons = Array::String(vec![StringValue::from(finish.clone())]);
            self.span.set_attribute("gen_ai.response.finish_reasons", Value::Array(reasons));
        }
        let attributes = [self.attributes(), vec![KeyValue::new("gen_ai.token.modality", "text")]].concat();
        instruments().input_tokens.add(input, &attributes);
        instruments().output_tokens.add(u.output_tokens, &attributes);
    }

    fn attributes(&self) -> Vec<KeyValue> {
        let error = self.error.clone().map(|e| KeyValue::new(ERROR, e));
        [
            KeyValue::new("gen_ai.operation.name", "chat"),
            KeyValue::new(PROVIDER, self.provider),
            KeyValue::new("gen_ai.request.model", self.model.clone()),
        ]
        .into_iter()
        .chain(error)
        .collect()
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        if let Some(error) = &self.error {
            self.span.set_attribute(ERROR, error.clone());
            if error != CANCELLED {
                self.span.set_status(Status::error(error.clone()));
            }
        }
        instruments().duration.record(self.started.elapsed().as_secs_f64(), &self.attributes());
    }
}

#[cfg(test)]
mod tests;
