# ADR 0001: Spans on operations, and SLIs without SLOs

Status: Accepted
Date: 2026-12-30

## Context

agentd times each request, SQL statement, storage and secret operation, and model call. It does not show which
service operation or agent step they belong to. A team that runs agentd needs measurements to set its targets on.

## Decision

- Agent steps, service operations and outside calls get a span each. Nothing else gains one.
- A failed operation marks its span as failed. No span holds a log line or error text.
- One metric times operations by area and outcome.
- agentd sends eight SLIs. It sets no target, budget or SLO alert: the team that runs it does.

## Alternatives considered

- **A span on every function.** One step recorded 89 spans, and error text from each reached the logs. Rejected.
- **SLOs shipped with agentd.** A target depends on who runs agentd and for whom. Rejected.
- **Instrumentation from outside the process (eBPF).** It sees only traffic agentd already records.
- **Labels by function.** Up to about 32,000 series: 720 functions, 3 outcomes, 15 series to a histogram. Traces hold
  that detail.

## Consequences

- A slow helper shows as time inside its operation, not as a span of its own.
- A team that wants targets or alerts builds them on the SLIs.
- A failed span says which operation failed; its trace id leads to the log line that says why.
