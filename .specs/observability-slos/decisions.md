# Observability and SLOs: decisions

agentd shows what a slow or failed request, agent step or outside call spent its time on, and measures itself
against eight targets on a local Grafana ([ADR 0001](adr/0001-spans-and-slos.md)). Requirements are in
[requirements.md](requirements.md), evidence in [dependencies.md](dependencies.md).

**Terms.** *Span*: the timed record of one piece of work in a trace. *Operation*: an agent step, a service operation
(create a session, archive a vault), or a call to a model provider, an MCP server, a webhook endpoint, an OAuth token
endpoint, a price or model list, or Temporal. *Area*: the part of agentd an operation belongs to (`sessions`, `engine`). *SLO*: a target
over 4 rolling weeks. *Error budget*: the failures an SLO allows. *Burn rate*: how fast the budget goes; at 1 it
lasts exactly 4 weeks.

## Industry practice

| Practice | Source | Here |
|---|---|---|
| A span is a unit of work of real duration, or a call to another service, not every function | Tempo best practices; OpenTelemetry traces | Followed (D2) |
| A failed operation marks its span as an error; a refused request does not | OpenTelemetry, recording errors and HTTP spans | Followed (D5) |
| A failed span and its duration metric carry `error.type` | OpenTelemetry, recording errors | Departed: `outcome` says refused or failed, which keeps the labels few (D7); the log line under the same trace id says which error |
| Span text holds no sensitive detail | OpenTelemetry, recording errors | Followed, and stricter: no error text at all (D6) |
| IDs stay in traces; metric labels stay few | SRE Workbook, monitoring | Followed (D7) |
| Success targets alert on burn rate over a long and a short window | SRE Workbook, alerting on SLOs | Followed (D11) |
| A speed target is the share of requests under a limit | SRE Workbook, implementing SLOs | Departed: percentiles (D10) |

## Decisions

| # | Decision | Source |
|---|---|---|
| D1 | agentd exports over OTLP and picks no backend. The dashboard and alert rules serve the local stack in `docker/observability`; production alarms belong to the infrastructure. | User, 2026-12-05 ("just locally"); runtime-parity D54 |
| D2 | Only operations get a span of their own. Routes, helpers, command-line tools and store methods get none: the request, SQL statement, storage, secret and model call spans already time them. | User, 2026-12-30 ("exactly", to spans on requests, agent steps, service operations and outside calls) |
| D3 | Every operation has a span (OB-1), which meets the 99% coverage asked for on 2026-12-05. No CI check counts spans. | Decided by Claude: a check over every function would ask for the spans D2 removes |
| D4 | An agent step is a trace of its own, found by session id. A task that outlives its caller starts under no span. | User, 2026-12-05, on the written design |
| D5 | An operation ends `ok`, `rejected` (the caller can fix it) or `error` (agentd or a dependency failed). Only `error` marks the span as failed. The error's kind and status decide, never its message. A call to an outside service that ends in a 4xx or 5xx is `error`: the status is the other service's. An operation that returns no error reports its own outcome. One cut off by its deadline is `error`. One stopped because its caller left or interrupted it is `ok`: agentd did as asked. | Decided by Claude; OpenTelemetry (A4) |
| D6 | A span holds no log line, so no error text reaches one. A log line about a refused operation gives the error's kind and status, never what the caller sent. A model provider's reply or error body may be in a log line. | Decided by Claude (user-profiles UP-22) |
| D7 | One metric, `agentd.operation.duration`, times operations, labelled by area and outcome only. | User, 2026-12-05 (raised the number of series); decided by Claude |
| D8 | A function that only waits, sleeps or loops has no span. A model call's span is the exception and covers its tries. | User, 2026-12-05 ("Yes, fix them") |
| D9 | HTTP calls to model providers, MCP servers, webhooks, OAuth token endpoints and the price and model lists carry `traceparent`: a trace id, a span id and the sampled flag. They carry no `tracestate`, which can hold a caller's text. AWS SDK, Temporal and Kafka calls carry neither. | User, 2026-12-05; no `tracestate` decided by Claude (A10) |
| D10 | Speed targets are reported and alerted as percentiles. | User, 2026-12-05 ("All these are percentiles") |
| D11 | A success target pages at burn rate 14.4 (1 h and 5 min) or 6 (6 h and 30 min), and opens a ticket at 3 (1 day and 2 h) or 1 (3 days and 6 h). A speed target pages or opens a ticket when its percentile is over the limit in both windows of 1 h and 5 min, or 6 h and 30 min. | User, 2026-12-05, on the written design |
| D12 | The targets are the table below. A turn that fails because the model provider is down counts as failed. A turn runs from a thread's start of work to its first idle after it, and is counted per thread, so another thread's end never hides a failed one. A grader's thread is not counted: a grade ends with no stop reason. | User, 2026-12-05; API availability at 99.95%: user, 2026-12-31; what a turn is, decided by Claude |
| D13 | Step start is p99 at most 5 s, here and in runtime-parity, whose SLO table links to this one. | User, 2026-12-05 |
| D14 | A webhook delivery is counted when its end is first saved, and only then, so it is counted once however often the feed hands it over. A save that finds an end already there changes nothing. | Decided by Claude: the feed hands a delivery over again when its end was not saved, or was saved and not acknowledged |
| D15 | The existing seven alert rules stay as they are. | User, 2026-12-05, on the written design |
| D16 | CI runs every SLO rule's query on made-up data that must fire and data that must not. | User, 2026-12-05, on the written design |

## Targets

Each success target is good over all, over 4 rolling weeks. Each speed target is a percentile of the metric's histogram.
All come from Prometheus on the local stack.

| SLO | Measure | Metric | Target |
|---|---|---|---|
| API availability | responses that are not 5xx, over all responses | `http.server.request.duration`, by status | 99.95% |
| API speed | response time, without event streams and work polling, which wait on purpose | `http.server.request.duration`, by route | p90 at most 100 ms, p99 at most 500 ms |
| Agent turns | turns that end `end_turn`, `requires_action` or `budget_reached`, over all turns, each thread's counted on its own | `agentd.loop.turns`, by stop reason | 99% |
| Step start | a due step's wait for a worker | `agentd.loop.step_wait` | p99 at most 5 s |
| Stream delivery | an event's commit to its broadcast to the session's open streams on a replica | `agentd.stream.delivery_lag` | p99 at most 1 s |
| Fire lag | a scheduled fire's start after its due time | `agentd.scheduler.fire.lag` | p99 at most 60 s |
| Scheduled fires | fires that ran or were skipped, over those and the dropped ones | `agentd.scheduler.fires`, by outcome | 99% |
| Webhooks | deliveries answered 2xx within 3 attempts, over all that ended | `agentd.webhook.deliveries`, by outcome | 99% |

## Known limits

- With little traffic one failure spends much of a budget, most of all API availability's. The rules page no one today, so nothing is done about it.
- Stream delivery takes one sample for each event a tail reads (a replica's one reader of a session, shared by its open
  streams), just before the tail's broadcast to them. It takes none per stream: the way from the broadcast to each
  client is not measured, nor is a client cut off because it reads too slowly. An event a stream fills in from the log
  records nothing.
- A webhook delivery whose end cannot be saved is not counted, nor is a turn or delivery saved just before its process
  stops.
- agentd exports its counts every 60 seconds unless `OTEL_METRIC_EXPORT_INTERVAL` says otherwise (A15). An outcome's count
  that leaves 0 before the backend receives its first export has no earlier 0 to compare with (A16), so those first
  turns, fires or deliveries do not show in a target. agentd does not wait for a metrics backend before it takes work.
- API availability does not show the 5xx answers of a method, route and status that come before the backend receives that
  series' first export (A16). agentd records no 0 for those: a 0 for every route and status would add many series.
- A grader that fails does not show in the turns target.
- No alert is sent to anyone: the rules show as firing in the local Grafana.
- agentd does not export its version, so the dashboard does not show when a new one started.
- Targets are first guesses. They are reviewed after 4 weeks of real traffic.
