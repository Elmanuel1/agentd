# Observability and SLOs: dependencies

Published pages were read on 2026-12-30.

| # | Fact | Status | Evidence |
|---|---|---|---|
| A1 | Work of significant duration and calls to other services deserve a span, not every function. | VERIFIED | "Creating a new span for any work that has a relatively significant duration": https://grafana.com/docs/tempo/latest/set-up-for-tracing/instrument-send/best-practices/ |
| A2 | A span's name is general and its ids are attributes. | VERIFIED | "The span name SHOULD be the most general string": https://opentelemetry.io/docs/specs/otel/trace/api/ |
| A3 | A failed operation sets its span's status to error, and should carry `error.type` on the span and on its duration metric. | VERIFIED | "SHOULD set the span status code to `Error`": https://opentelemetry.io/docs/specs/semconv/general/recording-errors/ |
| A4 | A 4xx leaves a server span's status unset and sets a client span's to error. | VERIFIED | "MUST be left unset in case of `SpanKind.SERVER`": https://opentelemetry.io/docs/specs/semconv/http/http-spans/ |
| A5 | `err` on `#[instrument]` emits an event holding the error's text at the level given. | VERIFIED | "will emit error events when the function returns `Err`": https://docs.rs/tracing/latest/tracing/attr.instrument.html |
| A6 | `tracing-opentelemetry` 0.34 sets a span's status from the field `otel.status_code`. agentd's request and port spans do this. | VERIFIED | "Set the span status code to one of the supported OpenTelemetry": https://docs.rs/tracing-opentelemetry/latest/tracing_opentelemetry/ |
| A7 | The Workbook pages at burn rate 14.4 over 1 h and 5 min and 6 over 6 h and 30 min, and tickets at 1 over 3 days and 6 h. Only its sample rules add 3 over 24 h and 2 h. | VERIFIED | "Page, 1 hour, 5 minutes, 14.4, 2%" (table 5-8): https://sre.google/workbook/alerting-on-slos/ |
| A8 | The Workbook states a speed target as a share of requests under a limit. | VERIFIED | "The proportion of requests that were faster than some threshold": https://sre.google/workbook/implementing-slos/ |
| A9 | A percentile read from buckets is off by up to its bucket's width, so the buckets have edges at the limits. | VERIFIED | "Error is limited by the width of the bucket": https://prometheus.io/docs/practices/histograms/ |
| A10 | `traceparent` holds a version, a trace id, a parent id and flags. `tracestate` holds text its senders choose. | VERIFIED | "The tracestate field may contain any opaque value in any of the keys"; section 3.2 lists the four fields: https://www.w3.org/TR/trace-context/ |
| A11 | The Rust SDK's `TraceContextPropagator` sends `tracestate` beside `traceparent`, and agentd reads both from its caller. | VERIFIED | Read in `opentelemetry_sdk` 0.33.1 and `crates/api/src/telemetry/http.rs`; https://docs.rs/opentelemetry_sdk/latest/opentelemetry_sdk/propagation/struct.TraceContextPropagator.html |
| A12 | `promtool test rules` runs PromQL on series written in a test file and compares the result. | VERIFIED | "You can use `promtool` to test your rules" (`promql_expr_test`): https://prometheus.io/docs/prometheus/latest/configuration/unit_testing_rules/ |
| A13 | Grafana's provisioned rules are not a Prometheus rule file: the query is in `data[].model.expr`. So the tests take each query out of the file. | VERIFIED | "list of query objects that should be executed on each evaluation", under `data`: https://grafana.com/docs/grafana/latest/alerting/set-up/provision-alerting-resources/file-provisioning/ |
| A14 | With a span on every function one model step recorded 89 spans, and 720 functions had one. With spans on operations alone, 154 do. | VERIFIED | Local run, 2026-12-05; `tracing::instrument(` in `crates` at 26f9fadb and c9ea7dfc, less two test functions |
