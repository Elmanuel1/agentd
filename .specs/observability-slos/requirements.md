# Observability and SLOs: requirements

EARS requirements for operation spans, their metric, and the SLO dashboard and alerts ([decisions](decisions.md),
[ADR 0001](adr/0001-spans-and-slos.md)).

| Pattern | Form |
|---|---|
| Ubiquitous | The `<system>` shall `<response>`. |
| Event-driven | When `<trigger>`, the `<system>` shall `<response>`. |
| Unwanted | If `<condition>`, then the `<system>` shall `<response>`. |

**Systems:** agentd; the local stack (`docker/observability`); CI. **Terms** are in [decisions](decisions.md).

**Build order:** one code PR.

| ID | Requirement |
|---|---|
| OB-1 | When an operation runs, agentd shall record one span named `<area>.<operation>`. |
| OB-2 | agentd shall record no operation span for a route, a helper, a command-line tool or a store method. |
| OB-3 | When an agent step runs, agentd shall record it as a trace of its own with `session.id`, `thread.id` and `step.attempt`. |
| OB-4 | If an operation fails with outcome `error`, then agentd shall mark its span as failed. |
| OB-5 | If an operation is refused with outcome `rejected`, then agentd shall leave its span's status unset. |
| OB-6 | agentd shall put no error message, request body, prompt, model reply, secret or token on a span. |
| OB-7 | If an operation is refused, then agentd shall log no text the caller sent. |
| OB-8 | When an operation ends, agentd shall record its duration on `agentd.operation.duration`. |
| OB-9 | agentd shall label `agentd.operation.duration` with area and outcome only. |
| OB-10 | When an operation handles an error and succeeds, agentd shall record its outcome as `ok`. |
| OB-11 | When agentd calls a service of D9 over HTTP inside a span, agentd shall send that span's `traceparent`. |
| OB-19 | agentd shall send no `tracestate` header. |
| OB-12 | When a webhook delivery's end is first saved, agentd shall count it once on `agentd.webhook.deliveries` by its outcome, `delivered` or `dropped`. |
| OB-13 | The local stack shall show the p50, p90, p95 and p99 of each speed target beside its limit. |
| OB-14 | The local stack shall show each success target's measure, budget left and burn rate. |
| OB-15 | If a success target's budget burns at a D11 rate in both windows, then the local stack shall fire that target's page or ticket rule. |
| OB-16 | If a speed target's percentile is over its limit in both D11 windows, then the local stack shall fire that target's page or ticket rule. |
| OB-17 | When CI runs, it shall fail if an SLO rule stays quiet on data that breaks its target. |
| OB-18 | When CI runs, it shall fail if an SLO rule fires on data that meets its target. |
| OB-20 | If a call to an outside service ends in a 4xx or 5xx, then agentd shall record that operation's outcome as `error`. |
| OB-21 | When a task outlives its caller, agentd shall start it under no span. |
| OB-22 | agentd shall record no operation span for a function that only waits, sleeps or loops. |
| OB-23 | When agentd starts, it shall record 0 for each turn, fire and webhook outcome a success target reads, so that a failure after the metrics backend first receives the 0 shows. |
| OB-24 | If a SQL statement fails for any reason but a unique violation, which refuses the caller, then agentd shall mark its span as failed. |
| OB-25 | If an operation's deadline passes before it ends, then agentd shall record its outcome as `error`. |
| OB-26 | If an operation stops because its caller left or interrupted it, then agentd shall record its outcome as `ok`. |
| OB-27 | If a model call is interrupted, then agentd shall leave its span's status unset. |
| OB-28 | When the end of a thread's turn (D12) is saved, agentd shall count that turn once on `agentd.loop.turns` by the thread's stop reason. |
| OB-29 | agentd shall count no turn of a grader's thread. |

## What is left to build

| Part | Requirements |
|---|---|
| Spans on the dreams service's operations, the update of one memory and the notification sent to an MCP server | OB-1 |
| Mark a failed operation's span as failed | OB-4, OB-5 |
| Decide the outcome from the error's kind and status, matched exactly | OB-4, OB-5, OB-10 |
| The agent step, the webhook send, the MCP probe and the OAuth token request report their own outcome | OB-4, OB-20 |
| Put the webhook, model call and scheduled fire deadlines inside their operations, so that a timeout is not recorded as `ok` | OB-25 |
| Stop marking an interrupted model call's span as failed (`cancelled`) | OB-27 |
| Count turns by each thread's end, after the step's commit; today only the session's end counts, before the commit, and a budget stop hides a failed thread | OB-28, OB-29 |
| Save a delivery's end only when none is saved, and count only that save; today a repeated handover counts again, and a retry counts before its save | OB-12 |
| Keep log lines off spans: request, statement, storage and step failures are on them. A failed SQL statement then marks its span itself; today its `error` log line does | OB-6, OB-24 |
| Log a refused operation by its error's kind, for every error type (`ApiError` already does) | OB-7 |
| Send `traceparent` alone | OB-19 |
| The rule tests in CI: `promtool test rules` runs each query taken from the Grafana rule file | OB-17, OB-18 |
| Set the API availability target to 99.95% in the dashboard, the alert rules and the guide | OB-14, OB-15 |

The rest is on the code PR's branch.

## Rollout

1. The code PR merges on green CI, one `perf-smoke` run and a live check on the local stack.
2. No migration and no new setting. Traces and metrics leave agentd only where OTLP export is already on.
3. A reader of span events finds those lines in the logs, under the same trace id.

## Out of scope

A hosted backend, production alarms, automatic instrumentation from outside the process, a coverage check, and
`traceparent` on AWS SDK, Temporal and Kafka calls.
