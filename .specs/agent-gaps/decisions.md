# Agent gaps: decisions

Four gaps between agentd and Anthropic's hosted Managed Agents API ("live"): attached memory stores the agent is
never told about, a grader that can pass work against an empty rubric, an MCP call repeated after a crash, and Dreams.
Each row names who decided and when. "Claude" rows are open to the user's veto.

## Scope

| # | Decision | Source |
|---|---|---|
| D1 | The work is memory stores, the grader, MCP calls and Dreams. | User, 2026-12-27 ("Plan all") |
| D2 | A session that asks for `async_tools` keeps getting a clear error. | User, 2026-12-27 ("Leave out for now") |
| D3 | The weekly quality check on a real model is planned later. | User, 2026-12-27 ("We don't need that for now. Later") |
| D4 | Where live's behaviour is documented or was probed, agentd copies it, error texts included. | User, standing (runtime-parity D3) |

## Memory stores

| # | Decision | Source |
|---|---|---|
| D5 | A session's memory store resource carries live's fields, and `mount_path` is live's `/mnt/memory/<slug>`. | Live, dependencies A1 to A4 |
| D6 | The store's `name` and `description` are copied to the session at create, as live returns them on the session, so a step reads no store. | Claude, 2026-12-27: no extra read per step |
| D7 | The sandbox image makes `/mnt/memory` writable to the worker before agentd sends a `mount_path`. | Dependencies A6: the worker fails the whole work item when it cannot create the folder |

## Grader

| # | Decision | Source |
|---|---|---|
| D8 | A rubric file is read when the outcome is accepted, and its text is stored on the event as a `text` rubric. A file that does not exist is a 400. | Live, dependencies B1 to B3 |
| D9 | A `satisfied` grade with an unmet criterion counts as `needs_revision`. A `satisfied` or `needs_revision` grade that lists no criterion, and a grade with an unknown result, is asked for again. | Claude, 2026-12-27: the grader's own instructions define `satisfied` as every criterion met |
| D10 | The grade does not record which version of the files was checked. | Live does not record it; runtime-parity D62 ("Anthropic wins all the time") |
| D11 | The grader keeps every sandbox tool of the toolset. | Existing design: it checks the work by every means the sandbox has |

## MCP calls

| # | Decision | Source |
|---|---|---|
| D12 | agentd saves a started mark before each MCP call. After a crash the call is not repeated: the model is told it may have run and to check first. An interrupt or a deny of a sent call is answered the same way. | User, 2026-12-27 ("Don't repeat, tell the model"). Live's "Please retry" is recorded for built-in calls only (runtime-parity L-6) |
| D13 | The mark is a private note on the call's own event row, beside the notes the loop already keeps there. No table, column or event is added. | Claude, 2026-12-27: runtime-parity D3 allows no event live does not have |
| D14 | A server's tool annotations never decide a retry. | MCP specification: annotations are untrusted (dependencies C2) |

## Fault tests

| # | Decision | Source |
|---|---|---|
| D25 | CI breaks the real services while agentd works: Kafka rebalances, and killed, stopped and hung brokers, databases and replicas. | User, 2026-12-27 ("Fault testing. Trigger rebalances on Kafka etc.") |
| D26 | Faults are injected with `docker` commands, signals and `pg_terminate_backend`, in a CI job of its own. | Claude, 2026-12-27: no new dependency, and a broken service cannot fail an unrelated test |
| D27 | A fault that shows a bug is fixed in the PR whose test shows it. | Claude, 2026-12-27: a known failure does not land on `main` |
| D28 | The fault tests come from the documentation of Kafka, librdkafka, Debezium, PostgreSQL and Valkey: each documented way to lose, repeat, reorder or stall a change has a test, a setting that prevents it, or a stated reason for no test. | User, 2026-12-27 ("Check all Kafka and debezium documentation and see which can have adverse effects so we can fault test it") |
| D29 | A record that cannot be read is an `ERROR` and is passed over, as the handlers already do for a row that does not decode. | Claude, 2026-12-27: a person must act, and one bad record does not stop the ones behind it |

## Dreams

| # | Decision | Source |
|---|---|---|
| D15 | Dreams are built now from live's documentation. | User, 2026-12-27 ("Build now from the docs"), knowing live answers 404 on this account |
| D16 | A dream is one job with live's five routes. The schedule, pause, runs, proposer and review gate of the unserved `dreams` crate are removed. | Live, dependencies D1; follows from D15 |
| D17 | `dream_runs` is dropped, and `dreams` loses `name` and gains `due_at` and `archived_at`. | Dropping `dream_runs`: user, 2026-12-27 ("Build now from the docs", an option that named it). `name` and `archived_at`: live's fields (DRC). `due_at`: Claude, 2026-12-27, for D18, open to veto on this spec's PR |
| D18 | The `dreams` row is its own queue: a replica claims a due row under a lease. The cron fire queue is not used, because it drops a fire that has no repeating schedule. | Claude, 2026-12-27: `ports/fire/worker.rs` |
| D19 | A dream runs as an ordinary session on a `cloud` environment with no outbound hosts, with one agent that has `read`, `write`, `edit`, `glob` and `grep`. | Live runs a dream as a session (D3); the tools follow Anthropic's recipe (D7), since transcripts are untrusted text |
| D20 | The dream's instructions follow Anthropic's published recipe. | Live's prompt is not published; dependencies D7 |
| D21 | A dream not ended 6 hours after it was created fails with `timeout`. | Claude, 2026-12-27: live publishes no limit; the recipe's 50 long transcripts took about 10 minutes |
| D22 | A dream has no approval step. | Live has none; explained to the user 2026-12-27 |
| D23 | The dream runner's claim token is the `due_at` value it last wrote, so no owner column is added. | Claude, 2026-12-27: each later write matches on it, and a cancel changes it |
| D24 | Dreams is a PR of its own. | Claude, 2026-12-27: it rewrites a crate and its tables and shares no code with the other work, and one PR of both would near the 100-file review limit |
