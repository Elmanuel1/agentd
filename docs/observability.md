# Observability

agentd emits traces, metrics and logs at every boundary it crosses: each request it serves, each SQL statement
and pooled connection, each blob and secret operation, and each scheduled fire. Each signal names its
boundary, its operation and its outcome, so a failure points at the boundary that failed. The code lives in
`crates/api/src/telemetry`.

Traces, metrics and logs go over OTLP to any OpenTelemetry collector when `OTEL_EXPORTER_OTLP_ENDPOINT` is
set (`docs/configuration.md`). Logs always go to stdout too.

## Signals

| Boundary | Where | Span | Metric | Failure log |
|---|---|---|---|---|
| Inbound HTTP, every route and unknown paths | `telemetry::http::observe`, a layer on every route | `GET /v1/agents/{id}` with method, route, status code and request id; W3C `traceparent` is honoured | `http.server.request.duration` (s) by method, route template, status code; `http.server.active_requests` | `error` on 5xx, with the cause |
| Event streams | the same layer, on `text/event-stream` responses | inside the request span | `agentd.sse.active_streams`, held until the client disconnects | |
| Live streams | `sessions::service::stream`, in each session's tail | | `agentd.stream.fills` by `source` (`history`, read from the Valkey stream; `postgres`, read from the log); `agentd.stream.delivery_lag` (s), an event's send on a stream minus its commit, for events read from the live stream (a fill from the log records none) | `warn` on a failed read of the live stream or the log |
| The step queue | `telemetry::steps`, a count every 10 s on every replica | | `agentd.loop.steps_due` and `agentd.loop.steps_leased`, the queue's due and leased steps; every replica reads the same table, so take the maximum, not the sum | `warn` |
| The loop | `engine::metrics`, in every step | | `agentd.loop.step_wait` (s), a due step's wait for a worker; `agentd.loop.model_call_duration` (s) by provider and outcome, retries included; `agentd.loop.turns` by stop reason; `agentd.loop.events_read` per step and `agentd.loop.events_appended`; `agentd.loop.compactions` and `agentd.loop.mcp_calls` by outcome | `warn` on a failed step |
| The change feed's slot | `telemetry::feed`, a read of the slot every 10 s on every replica | | `agentd.feed.slot.retained_wal` and `agentd.feed.slot.safe_wal` (bytes), `agentd.feed.slot.lost` (0 or 1), `agentd.feed.wal_written` (bytes, a counter); take the maximum across replicas; absent while the slot cannot be read | `warn` |
| Event retention | `sessions::retention`, every 5 minutes on the replica that holds its lock | | `agentd.retention.last_success` (s), when this replica last completed a run, while `AGENTD_EVENT_RETENTION_DAYS` is set | `warn` |
| The cleanup sweep | `store_postgres::sweep`, every hour on the replica that holds its lock, the first an hour after the start | | | `info` after each run with the secrets and blobs removed and the removals that failed; `warn` on a failed removal or run |
| Postgres statements | `telemetry::db`, diesel `Instrumentation` on every pooled connection | `SELECT postgres` and so on, under the request | `db.client.operation.duration` (s) by operation and outcome | `error`; a unique violation is `debug` (it is a 409) |
| Postgres connections | the pool's setup hook | | a failed `CONNECT` in `db.client.operation.duration`; `db.client.connection.count` (idle, used), `.max`, `.pending_requests` | `error` |
| Blobs, secrets | `telemetry::ports::Observed` around each port | `blobs.put`, `secrets.get` | `agentd.port.operation.duration` (s) by port, operation and outcome | `warn` |
| Scheduled fires | `Observed` around each module's fire handler | `fires.deployment` (the one fire kind today) | the same, port `fires` | `warn` |
| Operations | `telemetry::operation`, when an operation's span closes | `<area>.<module>::<fn>` | `agentd.operation.duration` (s) by area and outcome | |
| Webhooks | `webhooks::sender`, when a delivery ends | | `agentd.webhook.deliveries` by `outcome` (`delivered`, `dropped`) | `warn` on an attempt that cannot be sent |
| The scheduler | `telemetry::scheduler`, in the tick and the fire workers; the due count every 30 s on every replica | | `agentd.scheduler.fires` by `outcome` (`enqueued`, `ran`, `retried`, `skipped`, `dropped`); `agentd.scheduler.fire.lag` (s), a run's start minus its due time (buckets 0.5 s to 30 minutes); `agentd.scheduler.fires.due`, the due fires not done, the same table on every replica, so take the maximum | `warn` on a retry or a skip, `error` on a drop |

Every boundary operation is covered: 49 route registrations plus the unknown-path fallback, every statement
through the pool, every operation of the blob and secret ports (put, get, delete, list), and every fire kind. Inside a request, time
between boundaries is the request span's own time. Not covered: the schedule outbox's relay, the S3 SDK's
internal retries and the list-price read from `AGENTD_MODEL_PRICES_URL` (`engine::model::price_feed`, at start and
once a day, `warn` when a read fails); all three log, but emit no boundary metric.

A 5xx response body says only `Internal server error` (or `Overloaded` for a 529), as the live API does. The
real cause stays on the server, in the `request failed` log line and the span.

The boundary histograms use the OpenTelemetry HTTP buckets in seconds (5 ms to 10 s). The others have edges at
their SLO's threshold.

## Local stack

`docker/observability/compose.yaml` runs Grafana with the OpenTelemetry collector, Prometheus, Tempo and Loki
(`grafana/otel-lgtm`), with the agentd dashboard and alert rules provisioned:

```bash
export GRAFANA_ADMIN_PASSWORD=$(openssl rand -hex 16)
docker compose -f docker/observability/compose.yaml up -d
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4317 ./target/debug/agentd
docker/observability/verify.sh
```

Grafana is at http://localhost:3000 (`admin` / `GRAFANA_ADMIN_PASSWORD`, which the stack requires; anonymous access is off), dashboard **agentd boundaries**: request rate, 5xx
ratio, p95 and open streams; requests, latency and errors by route; statements, their p95 and failures; the
connection pool; port operations by outcome; error and warning logs; failed traces.

`verify.sh` checks that every metric family reached Prometheus, that Tempo has traces and Loki has logs, and
that the dashboard and alert rules are provisioned.

## Alerts

| Rule | Fires when | Severity |
|---|---|---|
| `agentd-5xx-ratio` | more than 1% of requests answer 5xx for 5 minutes | page |
| `agentd-p95-latency` | p95 above 1 s for 10 minutes | warn |
| `agentd-sql-failures` | more than 0.05 failed statements or connections per second for 5 minutes | page |
| `agentd-port-failures` | a blob or secret port fails more than 0.05 times per second for 5 minutes | warn |
| `agentd-fire-failures` | any scheduled fire failed in the last 15 minutes | warn |
| `agentd-pool-saturated` | a request waited for a Postgres connection for 5 minutes | warn |
| `agentd-absent` | no agentd telemetry for 5 minutes | page |

The rules are in `docker/observability/grafana/alerts.yaml`. They read the metric names Prometheus gives
OTLP metrics (`http_server_request_duration_seconds` and so on) under `job="agentd"`.

## Operation spans

An operation is one unit of work worth a span: an agent step, a service operation (create a session, archive a
vault), or a call to a model provider, an MCP server, a webhook endpoint, an OAuth token endpoint or Temporal. Its
`async fn` carries `#[tracing::instrument(skip_all, name = "<area>.<module>::<fn>")]`. Routes, helpers, store methods
and adapters carry none: the request, statement, port and model call spans already time them. The dreams service and
the update of one memory have no span of their own. An area is the crate the function lives in (`sessions`,
`engine`). Spans record no request body, prompt, model output, secret or token. An operation that
fails logs its error at `debug`; an API error there gives its status and type, never its message, which can quote the
request.

- A loop step is a root span, `engine.step`, with `session.id`, `thread.id` and `step.attempt`. Search Tempo by
  `session.id` to see every step of a session.
- A task that outlives its caller (a loop, a subscription, a stream's tail, a webhook's retries) starts through
  `shared::task::detach`, under no span: each operation it runs is a trace of its own.
- Outbound HTTP (Anthropic and OpenAI-compatible providers, MCP servers, webhooks, OAuth refresh, the price and
  model lists) carries `traceparent` from `shared::trace::headers`. Calls through the AWS SDK do not.
- A line that can hold a model's reply has a target ending in `::reply`. It goes to the logs, with its trace id,
  and never onto a span.
- `agentd.operation.duration` (seconds) records each operation span when it closes, labelled `agentd.area` and
  `outcome`: `ok`, `rejected` when the function refused the caller (a 4xx, a resource that is missing or exists),
  or `error` when agentd or a dependency failed. Function names and ids stay in the traces.
- A function that only waits, sleeps or loops carries no span, so an area's percentiles measure work. A model call's
  own span is the exception: it covers its tries and the waits between them.

## SLOs

Latency SLOs are percentiles of a histogram. Success SLOs are a ratio of good events to valid events over 4 rolling
weeks.

| SLO | Measure | Target |
|---|---|---|
| API latency | `http.server.request.duration`, event streams and `work/poll`, which waits for work, excluded | p90 at most 100 ms, p99 at most 500 ms |
| Step start | `agentd.loop.step_wait`: time a due step waits before a worker claims it | p99 at most 5 s |
| Stream delivery | `agentd.stream.delivery_lag`: time from an event's commit to its send | p99 at most 1 s |
| Scheduled fire lag | `agentd.scheduler.fire.lag`: a fire's start minus its due time | p99 at most 60 s |
| API availability | responses that are not 5xx | 99.9% |
| Agent turns | turns that end `end_turn`, `requires_action` or `budget_reached` | 99% |
| Scheduled fires | fires that ran or were skipped, not dropped | 99% |
| Webhooks | deliveries answered 2xx within their 3 attempts (`agentd.webhook.deliveries`) | 99% |

`docker/observability/grafana/slo-alerts.yaml` holds one page and one ticket rule per SLO.

- A latency rule fires when the percentile is over its target in a long and a short window together: page over
  1 h and 5 min, ticket over 6 h and 30 min.
- A success rule fires when the error budget burns fast over a long and a short window together: page at burn rate
  14.4 (1 h and 5 min) or 6 (6 h and 30 min), ticket at 3 (1 day and 2 h) or 1 (3 days and 6 h). Burn rate 1
  spends the budget exactly over the 4 weeks.

The **agentd SLOs** dashboard shows p50, p90, p95 and p99 of each latency against its target, each success SLI with
its budget left and burn rate, and the operation metric by area (rate, error ratio, p50, p95, p99).
