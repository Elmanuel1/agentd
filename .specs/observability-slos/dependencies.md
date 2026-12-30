# Observability and SLOs: dependencies

Published pages were read on 2026-12-30.

| # | Fact | Status | Evidence |
|---|---|---|---|
| A1 | Work of significant duration and calls to other services deserve a span; a span per function call in a loop can make hundreds of worthless ones. | VERIFIED | https://grafana.com/docs/tempo/latest/set-up-for-tracing/instrument-send/best-practices/ |
| A2 | A span's name is general and its ids are attributes. | VERIFIED | https://opentelemetry.io/docs/specs/otel/trace/api/ |
| A3 | A failed operation sets its span's status to error; one that ends without an error leaves it unset; an error that was handled is not recorded on the operation. | VERIFIED | https://opentelemetry.io/docs/specs/semconv/general/recording-errors/ |
| A4 | A 4xx answer leaves a server span's status unset. | VERIFIED | https://opentelemetry.io/docs/specs/semconv/http/http-spans/ |
| A5 | `err` on `#[instrument]` emits an event holding the error's `Display` or `Debug` text at the level given. | VERIFIED | https://docs.rs/tracing/latest/tracing/attr.instrument.html |
| A6 | `tracing-opentelemetry` 0.34 sets a span's status from the field `otel.status_code`. agentd's request and port spans already do this. | VERIFIED | https://docs.rs/tracing-opentelemetry/latest/tracing_opentelemetry/; `crates/api/src/telemetry/http.rs`, `ports.rs` |
| A7 | The Workbook pages at burn rate 14.4 over 1 h and 5 min and 6 over 6 h and 30 min, and tickets at 1 over 3 days and 6 h; its sample rules add 3 over 24 h and 2 h. With low traffic one failure can page. | VERIFIED | https://sre.google/workbook/alerting-on-slos/ |
| A8 | The Workbook states a speed target as a share of requests under a limit. | VERIFIED | https://sre.google/workbook/implementing-slos/ |
| A9 | A percentile read from buckets is off by up to its bucket's width, so the buckets have edges at the limits. | VERIFIED | https://prometheus.io/docs/practices/histograms/ |
| A10 | `traceparent` holds ids and flags; vendors must not put personal data in it. | VERIFIED | https://www.w3.org/TR/trace-context/ |
| A11 | Before the cut one model step recorded 89 spans, and about 750 functions had one. | VERIFIED | Local run, 2026-12-05; count on the code PR's branch |
