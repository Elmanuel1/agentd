# ADR 0001: Spans on operations, and SLOs on a local Grafana

Status: Proposed
Date: 2026-12-30

## Context

agentd times each request, SQL statement, storage and secret operation, and model call. It does not show which
service operation or agent step they belong to, and nothing compares its speed or failures with a target.

## Decision

- Agent steps, service operations and outside calls get a span each. Nothing else gains one.
- A failed operation marks its span as failed. No span holds a log line or error text.
- One metric times operations by area and outcome.
- Eight SLOs show on the local stack's dashboard. Speed is in percentiles, success in error budgets.
- Production alarms stay with the infrastructure.

## Alternatives considered

- **A span on every function.** One step recorded 89 spans, and error text from each reached the logs. Rejected.
- **Speed as a share of requests under a limit**, as the SRE Workbook has it. The user reads speed in percentiles.
- **Instrumentation from outside the process (eBPF).** It sees only traffic agentd already records.
- **Labels by function.** Up to about 32,000 series: 722 functions, 3 outcomes, 15 series to a histogram. Traces hold
  that detail.

## Consequences

- A slow helper shows as time inside its operation, not as a span of its own.
- A percentile rule says a limit is broken, not how much budget is gone.
- A failed span says which operation failed; its trace id leads to the log line that says why.
