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
| The scheduler | `telemetry::scheduler`, in the tick and the fire workers; the due count every 30 s on every replica | | `agentd.scheduler.fires` by `outcome` (`enqueued`, `ran`, `session_failed`, `retried`, `skipped`, `dropped`); `agentd.scheduler.fire.lag` (s), a run's start minus its due time (buckets 0.5 s to 30 minutes); `agentd.scheduler.fires.due`, the due fires not done, the same table on every replica, so take the maximum | `warn` on a session that could not be created, a retry or a skip, `error` on a drop |

Every boundary operation is covered: 49 route registrations plus the unknown-path fallback, every statement
through the pool, every operation of the blob and secret ports (put, get, delete, list), and every fire kind. Inside a request, time
between boundaries is the request span's own time. Not covered: the schedule outbox's relay, the S3 SDK's
internal retries and the list-price read from `AGENTD_MODEL_PRICES_URL` (`engine::model::price_feed`, at start and
once a day, `warn` when a read fails); all three log, but emit no boundary metric.

A 5xx response body says only `Internal server error` (or `Overloaded` for a 529), as the live API does. The
real cause stays on the server, in the `request failed` log line, which carries the request's trace id.

The boundary histograms use the OpenTelemetry HTTP buckets in seconds (5 ms to 10 s). The others have edges
sized for what they measure.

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

An operation is one unit of work worth a span: an agent step, a service operation (create a session, archive a vault),
or a call to a model provider, an MCP server, a webhook endpoint, an OAuth token endpoint or Temporal. Its `async fn`
carries `#[tracing::instrument(skip_all, name = "<area>.<module>::<fn>")]`. Routes, helpers, store methods and
adapters carry none: the request, statement, port and model call spans already time them. An area is the part of
agentd the operation belongs to (`sessions`, `engine`, `scheduler`). Spans record no request body, prompt, model
output, secret or token. An operation that fails logs its error at `debug`; an API error there gives its status and
type, never its message, which can quote the request.

- A loop step is a root span, `engine.step`, with `session.id`, `thread.id` and `step.attempt`. Search Tempo by
  `session.id` to see every step of a session.
- A task that outlives its caller (a loop, a subscription, a stream's tail, a webhook's retries) runs on
  `tokio::spawn`, which carries no span over: each operation it runs is a trace of its own.
- Outbound HTTP (Anthropic and OpenAI-compatible providers, MCP servers, webhooks, OAuth refresh, the price and
  model lists) carries `traceparent`, and no `tracestate`, from `shared::trace::headers`. Calls through the AWS SDK
  do not.
- No log line is on a span: it goes to the logs, with its trace id. A failed operation's span has the error status and
  no text.
- `agentd.operation.duration` (seconds) records each operation span when it closes, labelled `agentd.area` and
  `outcome`: `ok`, `rejected` when the function refused the caller (a 4xx, a resource that is missing or exists),
  or `error` when agentd or a dependency failed, a panic included. Function names and ids stay in the traces. An
  operation that calls another counts once for each, so read requests from `http.server.request.duration`.
- A function that only waits, sleeps or loops carries no span, so an area's percentiles measure work. A model call's
  own span is the exception: it covers its tries and the waits between them.

## SLIs

agentd sends these measurements (service level indicators) and sets no target on them. The team that runs agentd
chooses the targets and the alerts.

| SLI | Kind | Measure | Metric |
|---|---|---|---|
| API availability | success | responses that are not 5xx, over all responses | `http.server.request.duration`, by status |
| API speed | speed | response time; event streams and work polling wait on purpose, so leave their routes out | `http.server.request.duration`, by route |
| Agent turns | success | turns that end `end_turn`, `requires_action` or `budget_reached`, over all turns, each thread's counted on its own | `agentd.loop.turns`, by stop reason |
| Step start | speed | a due step's wait for a worker | `agentd.loop.step_wait` |
| Stream delivery | speed | an event's commit to its broadcast to the session's open streams on a replica | `agentd.stream.delivery_lag` |
| Fire lag | speed | a scheduled fire's start after its due time | `agentd.scheduler.fire.lag` |
| Scheduled fires | success | fires that ran, over those that ran, could not create their session (`session_failed`), or did not run (`skipped`, `dropped`) | `agentd.scheduler.fires`, by outcome |
| Webhooks | success | deliveries answered 2xx within 3 attempts, over all that ended | `agentd.webhook.deliveries`, by outcome |
