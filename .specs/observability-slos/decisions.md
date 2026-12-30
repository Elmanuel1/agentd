# Observability and SLOs: decisions

agentd shows what a slow or failed request, agent step or outside call spent its time on, and measures itself
against eight targets on a local Grafana ([ADR 0001](adr/0001-spans-and-slos.md)). Requirements are in
[requirements.md](requirements.md), evidence in [dependencies.md](dependencies.md).

**Terms.** *Span*: the timed record of one piece of work in a trace. *Operation*: an agent step, a service operation
(create a session, archive a vault), or a call to a model provider, an MCP server, a webhook endpoint, an OAuth token
endpoint or Temporal. *Area*: the part of agentd an operation belongs to (`sessions`, `engine`). *SLO*: a target
over 4 rolling weeks. *Error budget*: the failures an SLO allows. *Burn rate*: how fast the budget goes; at 1 it
lasts exactly 4 weeks.

## Industry practice

| Practice | Source | Here |
|---|---|---|
| A span is a unit of work of real duration, or a call to another service, not every function | Tempo best practices; OpenTelemetry traces | Followed (D2) |
| A failed operation marks its span as an error; a refused request does not | OpenTelemetry, recording errors and HTTP spans | Followed (D5) |
| Span text holds no sensitive detail | OpenTelemetry, recording errors | Followed, and stricter: no error text at all (D6) |
| IDs stay in traces; metric labels stay few | SRE Workbook, monitoring | Followed (D7) |
| Success targets alert on burn rate over a long and a short window | SRE Workbook, alerting on SLOs | Followed (D11) |
| A speed target is the share of requests under a limit | SRE Workbook, implementing SLOs | Departed: percentiles (D10) |

## Decisions

| # | Decision | Source |
|---|---|---|
| D1 | agentd exports over OTLP and picks no backend. The dashboard and alert rules serve the local stack in `docker/observability`; production alarms belong to the infrastructure. | User, 2026-12-05 ("just locally"); runtime-parity D54 |
| D2 | Only operations get a span of their own. Routes, helpers, command-line tools and store methods get none: the request, SQL statement, storage, secret and model call spans already time them. | User, 2026-12-30 ("exactly", to spans on requests, agent steps, service operations and outside calls) |
| D3 | The 99% coverage target of 2026-12-05 counts operations as D2 defines them. No CI check counts them. | Decided by Claude: a check over every function would ask for the spans D2 removes |
| D4 | An agent step is a trace of its own, found by session id. A task that outlives its caller starts under no span. | User, 2026-12-05, on the written design |
| D5 | An operation ends `ok`, `rejected` (the caller can fix it) or `error` (agentd or a dependency failed). Only `error` marks the span as failed. The error's kind and status decide, never its message. | Decided by Claude |
| D6 | No span or log line holds what a caller sent or an error message that can quote it. A model's reply may be in a log line and is never on a span. | Decided by Claude (user-profiles UP-22) |
| D7 | One metric, `agentd.operation.duration`, times operations, labelled by area and outcome only. | User, 2026-12-05 (raised the number of series); decided by Claude |
| D8 | A function that only waits, sleeps or loops has no span. A model call's span is the exception and covers its tries. | User, 2026-12-05 ("Yes, fix them") |
| D9 | HTTP calls to model providers, MCP servers, webhooks, OAuth token endpoints and the price and model lists carry `traceparent`, a random trace id and nothing else. AWS SDK, Temporal and Kafka calls do not. | User, 2026-12-05 |
| D10 | Speed targets are reported and alerted as percentiles. | User, 2026-12-05 ("All these are percentiles") |
| D11 | A success target pages at burn rate 14.4 (1 h and 5 min) or 6 (6 h and 30 min), and opens a ticket at 3 (1 day and 2 h) or 1 (3 days and 6 h). A speed target pages or opens a ticket when its percentile is over the limit in both windows of 1 h and 5 min, or 6 h and 30 min. | User, 2026-12-05, on the written design |
| D12 | The targets are the table below. A turn that fails because the model provider is down counts as failed. | User, 2026-12-05 |
| D13 | Step start is p99 at most 5 s. It replaces the 1 s of runtime-parity's SLO table, which is updated to match. | The later of two user agreements: 2026-11-06 (1 s) and 2026-12-05 (5 s) |
| D14 | A webhook delivery is counted once, after its end is saved, or after its last retry when the save fails. | Decided by Claude |
| D15 | The existing seven alert rules stay as they are. | User, 2026-12-05, on the written design |
| D16 | CI runs every SLO rule's query on made-up data that must fire and data that must not. | User, 2026-12-05, on the written design |

## Targets

| SLO | Measure | Target |
|---|---|---|
| API availability | responses that are not 5xx | 99.9% |
| API speed | response time, without event streams and work polling, which wait on purpose | p90 at most 100 ms, p99 at most 500 ms |
| Agent turns | turns that end `end_turn`, `requires_action` or `budget_reached` | 99% |
| Step start | a due step's wait for a worker | p99 at most 5 s |
| Stream delivery | an event's commit to its send | p99 at most 1 s |
| Fire lag | a scheduled fire's start after its due time | p99 at most 60 s |
| Scheduled fires | fires that ran or were skipped, not dropped | 99% |
| Webhooks | deliveries answered 2xx within 3 attempts | 99% |

## Known limits

- With little traffic one failure spends much of a 99% budget. The rules page no one today, so nothing is done about it.
- Targets are first guesses. They are reviewed after 4 weeks of real traffic.
