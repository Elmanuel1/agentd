# Observability: decisions

agentd shows what a slow or failed request, agent step or outside call spent its time on, and sends eight measurements
of its speed and success. The team that runs agentd sets the targets and the alerts on them ([ADR
0001](adr/0001-spans-and-slos.md)). Requirements are in [requirements.md](requirements.md), evidence in
[dependencies.md](dependencies.md).

**Terms.** *Span*: the timed record of one piece of work in a trace. *Operation*: an agent step, a service operation
(create a session, archive a vault), or a call to a model provider, an MCP server, a webhook endpoint, an OAuth token
endpoint, a price or model list, or Temporal. *Area*: the part of agentd an operation belongs to (`sessions`,
`engine`). *SLI*: a measurement of how well agentd serves, such as the share of responses that are not 5xx. A *success SLI* is
good events over all events; a *speed SLI* is a histogram of durations. *SLO*: a target set on an SLI. *Error budget*:
the failures an SLO allows. *Burn rate*: how fast they are used up.

## Industry practice

| Practice | Source | Here |
|---|---|---|
| A span is a unit of work of real duration, or a call to another service, not every function | Tempo best practices; OpenTelemetry traces | Followed (D2) |
| A failed operation marks its span as an error; a refused request does not | OpenTelemetry, recording errors and HTTP spans | Followed (D5) |
| A failed span and its duration metric carry `error.type` | OpenTelemetry, recording errors | Departed: `outcome` says refused or failed, which keeps the labels few (D7); the log line under the same trace id says which error |
| Span text holds no sensitive detail | OpenTelemetry, recording errors | Followed, and stricter: no error text at all (D6) |
| IDs stay in traces; metric labels stay few | SRE Workbook, monitoring | Followed (D7) |

## Decisions

| # | Decision | Source |
|---|---|---|
| D1 | agentd exports over OTLP and picks no backend. The dashboard and alert rules in `docker/observability` serve local development; production alarms belong to the infrastructure. | User, 2026-12-05 ("just locally"); runtime-parity D54 |
| D2 | Only operations get a span of their own. Routes, helpers, command-line tools and store methods get none: the request, SQL statement, storage, secret and model call spans already time them. | User, 2026-12-30 ("exactly", to spans on requests, agent steps, service operations and outside calls) |
| D3 | Every operation has a span (OB-1), which meets the 99% coverage asked for on 2026-12-05. No CI check counts spans. | Decided by Claude: a check over every function would ask for the spans D2 removes |
| D4 | An agent step is a trace of its own, found by session id. A task that outlives its caller starts under no span. | User, 2026-12-05, on the written design |
| D5 | An operation ends `ok`, `rejected` (the caller can fix it) or `error` (agentd or a dependency failed). Only `error` marks the span as failed. The error's kind and status decide, never its message. A call to an outside service that ends in a 4xx or 5xx is `error`: the status is the other service's. An operation that returns no error reports its own outcome. One cut off by its deadline is `error`. One stopped because its caller left or interrupted it is `ok`: agentd did as asked. | Decided by Claude; OpenTelemetry (A4) |
| D6 | A span holds no log line, so no error text reaches one. A log line about a refused operation gives the error's kind and status, never what the caller sent. A model provider's reply or error body may be in a log line. | Decided by Claude (user-profiles UP-22) |
| D7 | One metric, `agentd.operation.duration`, times operations, labelled by area and outcome only. | User, 2026-12-05 (raised the number of series); decided by Claude |
| D8 | A function that only waits, sleeps or loops has no span. A model call's span is the exception and covers its tries. | User, 2026-12-05 ("Yes, fix them") |
| D9 | HTTP calls to model providers, MCP servers, webhooks, OAuth token endpoints and the price and model lists carry `traceparent`: a trace id, a span id and the sampled flag. They carry no `tracestate`, which can hold a caller's text. AWS SDK, Temporal and Kafka calls carry neither. | User, 2026-12-05; no `tracestate` decided by Claude (A10) |
| D10 | Each speed SLI is a histogram in seconds with edges sized for what it measures, so a backend can read any percentile from it. | User, 2026-12-05 ("All these are percentiles") |
| D11 | agentd sets no SLO. It ships no target, error budget, SLO dashboard or SLO alert rule: the team that runs agentd sets those on the SLIs. | User, 2026-12-31 ("We are only going to send the SLIs"); runtime-parity D54 |
| D12 | The SLIs are the table below. Each turn is counted by its stop reason, one that a model provider's outage ends included, and the team decides which count as failed: the table's split is the default. A turn runs from a thread's start of work to its first idle after it, and is counted per thread, so another thread's end never hides a failed one. A grader's thread is not counted: a grade ends with no stop reason. A scheduled fire fails in two ways, counted apart, and neither is a success. The scheduler did not run it: `skipped` or `dropped`. It ran and could not create its session: `session_failed`, while `fire_claims` keeps `ran` (durable-scheduler DS-7). | Decided by Claude; the two kinds of failed fire by User, 2027-01-01 |
| D13 | The specs hold one list of SLIs, here, and runtime-parity links to it. The guide (`docs/observability.md`) lists them for the team that runs agentd. | Decided by Claude |
| D14 | A webhook delivery is counted when its end is first saved, and only then, so it is counted once however often the feed hands it over. A save that finds an end already there changes nothing. | Decided by Claude: the feed hands a delivery over again when its end was not saved, or was saved and not acknowledged |
| D15 | The existing seven alert rules of the local stack stay as they are. | User, 2026-12-05, on the written design |
| D16 | CI tests no SLO rule, because agentd ships none (D11). | User, 2026-12-31 |

## SLIs

agentd sends each one over OTLP. The team that runs agentd picks the ones it needs and sets a target on them (D11).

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

## Known limits

- Stream delivery takes one sample for each event a tail reads (a replica's one reader of a session, shared by its open
  streams), just before the tail's broadcast to them. It takes none per stream: the way from the broadcast to each
  client is not measured, nor is a client cut off because it reads too slowly. An event a stream fills in from the log
  records nothing.
- A webhook delivery whose end cannot be saved is not counted, nor is a turn or delivery saved just before its process
  stops.
- agentd exports its counts every 60 seconds unless `OTEL_METRIC_EXPORT_INTERVAL` says otherwise (A15). An outcome's
  count that leaves 0 before the backend receives its first export has no earlier 0 to compare with (A16), so those
  first turns, fires or deliveries do not show in a rate. agentd does not wait for a metrics backend before it takes
  work.
- A rate of API availability leaves out the answers of a method, route and status, good or 5xx, that come before the
  backend receives that series' first export (A16). agentd records no 0 for those: a 0 for every route and status would
  add many series.
- After downtime, agentd's own scheduler writes only each schedule's latest missed occurrence (durable-scheduler DS-8).
  The older ones have no outcome, so the scheduled fires SLI leaves them out.
- `skipped` does not say whether a scheduled fire waited for a worker until its following occurrence, or started and
  was retried after errors until then. The `retried` count and the log do.
- A scheduled fire handled after its deployment was paused or archived makes no run, and the scheduled fires SLI counts
  it as a success.
- A grader that fails is not in the turns SLI.
- agentd does not export its version, so a dashboard cannot show when a new one started.
