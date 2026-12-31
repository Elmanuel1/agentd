# Requirements: runtime parity

**Date:** 2026-11-08
**Format:** EARS (Easy Approach to Requirements Syntax). Each requirement uses one pattern:

| Pattern | Template |
|---|---|
| Ubiquitous | The `<system>` shall `<response>`. |
| Event-driven | When `<trigger>`, the `<system>` shall `<response>`. |
| State-driven | While `<state>`, the `<system>` shall `<response>`. |
| Unwanted behaviour | If `<condition>`, then the `<system>` shall `<response>`. |
| Optional feature | Where `<feature>`, the `<system>` shall `<response>`. |

**Systems:** *agentd* (the one binary, in either role), *the API* (agentd in its `api` role: requests, streams,
the work queue), *the loop* (agentd in its `loop` role: steps), *the scheduler* (agentd's built-in schedule sink and
its fire inbox), *the change feed* (Debezium Server reading Postgres's WAL, and agentd's consumers of it). Section
11 records `agentd-worker`'s side of the contract, built in its own repository: *the launcher* (starts a sandbox per
work item), *the swap* (attaches `environment_variable` credentials at egress: the Cloudflare launcher's Durable
Object, or the optional AWS egress proxy) and *the fleet* (the Fargate launcher's tasks). Workers are not agentd: they
run in the container project (see Out of scope).

**Terms:**
- **Live:** Anthropic's hosted Managed Agents API, the behaviour agentd matches.
- **Worker:** the official SDK's `EnvironmentWorker`, which runs a session's tools and answers with
  `user.tool_result`.
- **Work item:** the queue entry that tells a worker a session needs it; its id is the session id.
- **Work secret:** the base64 JSON a poller receives with a work item; it carries the work token.
- **Work token:** the work item's `sessions_token`, the only credential a worker holds; it reaches its own session
  and work item only.
- **Environment key:** an `sk-ant-oat01-` Bearer token that lets a poller poll one queue.
- **Poller:** the process that polls a queue with an environment key and starts a worker per work item
  (`ant beta:worker poll --on-work`).
- **Runtime queue:** the work queue of `cloud` sessions, polled with our runtime environment key; its id in URLs is
  `runtime`.
- **Step:** one pass of a session's loop: read the session's event log, build the prompt, call the model, append the
  resulting events. A tool call ends a step.
- **Step queue:** the Postgres table of sessions with a step to run; a **loop worker** is an agentd replica in the
  `loop` role, which claims and runs steps.
- **Window:** a model's context window as its provider's model list gives it (CP-13). **Checkpoint:** the `agent.thread_context_compacted` event that
  holds a thread's summary and the last event it covers.
- **Placeholder:** `agentd-ph-<credential id>`, what a `cloud` sandbox sees in place of an `environment_variable`
  credential's value (D63).

**Build order:** work API (W, EV) → event log (F, E) → steps and the loop (S, L, M) → compaction (CP) → files for
workers (FO) → MCP (MC) → vaults (VA) → scheduler (K) → change feed (CH) → webhooks (H) → conformance (J) → removals (RM) → docs (DOC).

Source decisions: [decisions.md](decisions.md). Evidence: [dependencies.md](dependencies.md). The decision record:
[ADR 0001](adr/0001-agent-loop-in-agentd.md).

## 1. Work API

| ID | Requirement |
|---|---|
| W-1 | The API shall sign work tokens with the first key of the `AGENTD_WORK_TOKEN_KEYS` key ring and verify them with any key in it (D59). |
| W-20 | The API shall put the signing key's id in each work token, so that a token verifies while its key id is in the ring. |
| W-2 | The API shall keep work items, leases and hand-outs in Postgres. |
| W-3 | When a session's work is queued, the API shall use the session id as the work item id, one item per session, reused for every run. |
| W-4 | The API shall serve the work object with `actor: null` and set `started_at` when the item is queued. |
| W-5 | When a poller polls, the API shall hand each queued item to one poller. |
| W-6 | If an item handed out is not acknowledged within 5 s, then the API shall hand it out again. |
| W-7 | When a heartbeat has no `desired_ttl_seconds`, or 0, the API shall grant 300 s. |
| W-21 | When a heartbeat's `desired_ttl_seconds` is any other integer, the API shall grant it and echo it as given. |
| W-8 | If `desired_ttl_seconds` is not an integer, then the API shall answer 400 `invalid_request_error` "desired_ttl_seconds: Input should be a valid integer, unable to parse string as an integer". |
| W-9 | While a `stopping` item's lease has run out, the API shall serve it as `stopped` on every read, with no reaper task. |
| W-10 | While an `active` item gets no heartbeats, the API shall keep serving it as `active`. |
| W-11 | When a session is archived, deleted or terminated, the API shall move its item to `stopping`, or `stopped` when no worker holds it, and keep the item. |
| W-12 | The API shall issue the work secret with live's nine keys in live's order and types (`version`, `session_ingress_token`, `api_base_url`, `sources`, `auth`, `sessions_token`, `claude_code_args`, `environment_variables`, `use_code_sessions`), with `session_ingress_token` `""` and `claude_code_args` `{}`, the two values only live's Claude Code reads. |
| W-13 | When `agentd environment-keys create` runs, the API shall store only the key's peppered digest in `environment_keys`, bound to one organization, workspace and environment, and print the `sk-ant-oat01-` key once. |
| W-14 | The API shall accept each key in `AGENTD_RUNTIME_KEYS` as agentd's runtime key, bound to the runtime queue, holding only the keys' digests, in memory (D59). |
| W-24 | When an API key arrives, the API shall look its digest up under every pepper of `AGENTD_API_KEY_PEPPERS` in one query. |
| W-25 | When a key is found under a pepper other than the first, the API shall store its digest under the first. |
| W-26 | When `agentd admin-keys create` runs, the API shall store only the key's peppered digest in `admin_keys`, bound to one organization, and print the key once. |
| W-15 | If an environment key arrives as `x-api-key`, then the API shall answer 401 `authentication_error` "invalid x-api-key". |
| W-16 | If an environment key calls a route other than W-22's (runtime key only), its queue's `work` list, `poll`, `stats`, `ack`, `heartbeat`, `stop`, or the `GET`, events, stream and `POST …/events` of a session it reaches (a self-hosted key's environment's sessions; the runtime key's sessions on the runtime queue), then the API shall answer 403 `permission_error` with live's scope message. |
| W-17 | If an environment key reads a session it does not reach (W-16), then the API shall answer 404. |
| W-18 | If a workspace API key calls `work/poll`, then the API shall answer 401 `authentication_error` "Invalid bearer token". |
| W-22 | When agentd's runtime key calls `GET /v1/environments/{id}` for an environment with a work item on the runtime queue, the API shall serve the environment as it does to a workspace key (D39). |
| W-23 | If the runtime key calls `GET /v1/environments/{id}` for an environment with no work item on the runtime queue, then the API shall answer 403 `permission_error` with live's scope message. |
| W-19 | While a session is idle with `requires_action`, the API shall refuse every event but `user.tool_confirmation`, `user.custom_tool_result`, `user.tool_result` and `user.interrupt`, with live's 400 `invalid_request_error` "Invalid `<type>` event at events[`<i>`]: waiting on responses to events [`<ids>`]; only `user.tool_confirmation`, `user.custom_tool_result`, `user.tool_result`, or `user.interrupt` may be sent", read from the session's latest `session.status_idle`. |

## 2. Event log

| ID | Requirement |
|---|---|
| F-1 | When an event is appended or stamped processed on any replica, the API shall send it to every open stream of its session on every replica, in log order. |
| F-2 | When a session is deleted, the API shall end its streams on every replica with `session.deleted`. |
| F-3 | When a session is archived, the API shall end its streams on every replica. |
| F-6 | When a session is archived, the API shall terminate it in the archive's commit: status `terminated`, `session.status_terminated` appended, and its webhook deliveries written (D61). |
| F-4 | While a stream waits for a signal, the API shall also read its session's log on a 5 s timer with up to 1 s of random jitter, so that a dropped signal delays an event by at most about 6 s after every transaction holding a transaction id older than the event's, on any database of the server, has ended (F1). |
| F-5 | While Postgres is overloaded (a connection waits more than 1 s for the pool, or the database's connections pass 90% of `max_connections`), the API shall refuse a new event stream with 529 `overloaded_error` "Overloaded" and keep the streams already open. |
| F-7 | If a session is missing, deleted, in another workspace or outside the key's environment, then the API shall answer 404 `not_found_error` with the message `Session not found: <id>` (D65). |
| F-8 | While Postgres is overloaded, when a workspace or environment key opens a session's own event stream, the API shall answer 529 before it checks the id (D66). |
| E-2 | Where an event retention period is set (`AGENTD_EVENT_RETENTION_DAYS`, unset by default), the API shall delete the events of sessions archived longer ago than that period. |
| E-4 | When a session is deleted, the API shall delete its events through the event-log port after the commit that deletes the session row. |
| E-3 | Where a read replica is configured (`AGENTD_PG_READ_URL`), the API shall serve `events.list` from it; steps, streams and every write read the primary. |

## 3. Steps and the loop

| ID | Requirement |
|---|---|
| S-1 | When a client event, `user.tool_result` or `user.custom_tool_result` is appended, the API shall put the session on the step queue in the same commit. |
| S-10 | When a session is created with non-empty `initial_events`, the API shall return it with status `running`, insert it with its events and its step in one commit, and its first turn shall write `session.status_running` (D64, B34). |
| S-2 | The loop shall keep a step row for each thread with work and one for the session's own step, and claim a due one with `FOR UPDATE SKIP LOCKED` under a lease of `AGENTD_LOOP_LEASE_SECONDS` (30 s), which the step renews every third of its length while it runs and stops when its claim is gone, so that two loop workers never run one thread's step at once. |
| S-3 | A thread's step shall read its own events from the thread's latest checkpoint (a grader that compacted during its round, its round whole), the session-wide events (every `session.*` event, the outcome evaluation spans, and `user.message`, `user.interrupt`, `user.tool_confirmation`, `user.define_outcome` and `system.message`) and the answers to its calls, build the prompt and call the model with no transaction open, commit the call's start before the call, then in one commit release its claim, stamp the client events it read processed, append its events and wake the session's own step. |
| S-4 | If a loop worker's commit finds its claim gone (a takeover), then the loop shall roll the commit back. |
| S-5 | When a claim's lease runs out before its commit, the loop shall let another loop worker take the step over and run it again from the log. |
| S-6 | When a session is woken while its step runs, the loop shall run another step after the commit. |
| S-7 | The loop shall hold no session state in a replica's memory between steps and nothing while a tool runs. |
| S-8 | A loop worker shall claim steps while its replica's memory is under `AGENTD_MEMORY_TARGET` of its limit (default 0.8; the container's memory use less the page cache it can drop, its working set, over its limit, or the host's share in use where the container has no limit), with no count of steps, always running at least one, from one database pool of `AGENTD_DB_POOL_SIZE` connections (default 10), holding a connection only while it claims, reads or writes. |
| S-9 | The session's own step shall read every thread as S-3 reads one, with the content left out of each processed tool result that is not an error, and call no model. |
| R-1 | agentd shall run in the role its `AGENTD_ROLE` setting names: `api`, `loop`, or `all`. |
| R-2 | agentd shall export the number of due, unclaimed steps (`agentd.loop.steps_due`) and of leased steps (`agentd.loop.steps_leased`) as metrics, which the loop workers' autoscaler follows. |
| M-1 | The loop shall run at most `AGENTD_MODEL_CONCURRENCY_PER_WORKSPACE` model calls at once per workspace. |
| M-2 | When the model provider answers 408, 409, 429 or 5xx, the loop's model client shall retry with backoff and jitter, waiting at least the `retry-after` header when present, up to `AGENTD_MODEL_ATTEMPTS` inside the step's deadline. |
| M-3 | Where the provider supports prompt caching, the loop shall mark the system prompt and the tool list cacheable. |
| M-4 | The loop shall hold an account-wide budget per model provider of requests and input tokens per minute (`AGENTD_MODEL_RPM`, `AGENTD_MODEL_ITPM`) in Valkey; when a step would pass it, the loop shall defer the step to the next minute without calling the model. |
| M-5 | The loop shall take its model providers' keys from `AGENTD_ANTHROPIC_API_KEY` and `AGENTD_OPENROUTER_API_KEY` (D59). |
| L-1 | The loop shall build each model call's prompt from the session's event log. |
| L-13 | The loop shall apply each tool's permission policy, writing `agent.tool_use` with its evaluation. |
| L-14 | When the model calls a custom tool, the loop shall write `agent.custom_tool_use` and wait for the caller's `user.custom_tool_result`. |
| L-15 | When the agent delegates, the loop shall run the delegate on a thread of its own and record its thread events. |
| L-16 | The loop shall add each model call's usage to the session and record `session.usage`. |
| L-18 | If the session's budget is spent, then the loop shall stop the turn with `budget_reached`. |
| L-17 | The loop shall record `agent.thinking`, `span.model_request_start` and `span.model_request_end` for each model call. |
| L-21 | Where the model is an Anthropic model, the loop shall ask for thinking, adaptive or with a budget on the models that take one, and send each signed thinking block back unmodified in the thread's later calls (D47). |
| L-2 | When the model asks for a built-in tool on a `self_hosted` session, the loop shall write `agent.tool_use` and idle the thread and the session `requires_action` (`event_ids`), in the order `session.thread_status_idle`, `session.usage`, `session.status_idle`. |
| L-3 | When a `self_hosted` session's `user.tool_result` arrives, the loop shall write `session.status_running` and `session.thread_status_running` and continue. |
| L-4 | While a `cloud` session waits on built-in calls, the loop shall keep it `running` and record each `user.tool_result` as `agent.tool_result`. |
| L-5 | The loop shall run the outcome grader on a thread of its own between `span.outcome_evaluation_start` and `_end`, its built-in calls answered by a worker without idling the session, and take one more primary turn after the evaluation. |
| L-22 | The loop shall take the grader's grade from its reply's text, with no tool of agentd's own and no event live does not write (D62, B33). |
| L-23 | The loop shall compact a grader's thread as it compacts any thread (CP-1 to CP-12), with the grader's task right after the compaction block (D60). |
| L-6 | When the first `user.interrupt` arrives with an unanswered built-in call, the loop shall post `agent.tool_result` `is_error: true` "Tool execution was interrupted before completion. Please retry." and idle `end_turn`. |
| L-7 | When a second `user.interrupt` arrives, the loop shall force-stop the session's work. |
| L-24 | When a `user.interrupt` arrives with an unanswered MCP call that carries no started mark, the loop shall post `agent.mcp_tool_result` with L-6's error for it, also where the call waits for a person's approval (D67, B36, B37). A call that carries the mark is AG-27's. |
| L-25 | When a `user.interrupt` arrives with an unanswered custom tool call, the loop shall post `user.custom_tool_result` with L-6's error for it (D67, B36, B37). |
| L-26 | When a `user.message` arrives after an interrupt, the loop shall start a turn that answers it (D67, B36). |
| L-27 | When the loop reads an interrupt together with a `user.message`, `system.message` or `user.define_outcome` sent after it, the loop shall take that event in a new turn, after the interrupted turn idles `end_turn` (D67, B36). |
| L-28 | When a `user.interrupt` arrives, the loop shall start no model call before the new turn that takes a `user.message`, `system.message` or `user.define_outcome` sent after it (L-27, D67, B37). |
| L-29 | When a `user.interrupt` arrives, the loop shall start no MCP call before the new turn that takes a `user.message`, `system.message` or `user.define_outcome` sent after it, except one whose started mark was committed before the interrupt (L-27, D67, B36; the accepted risk in agent-gaps). |
| L-30 | If a denial or a result arrives for a call that an interrupt closed, then the loop shall post no second result for it (B36). |
| L-31 | If a thread's log holds a call that an interrupt left with no result, then the loop shall post the error result that L-6, L-24 or L-25 gives that kind of call, before the model call that answers the client's next message (D67). |
| L-32 | If a model call did not read an interrupt sent before it ended, then the loop shall keep that interrupt ahead of every input sent after it in the thread's later prompts (D67). |
| L-8 | When a step needs a worker, the loop shall queue the session's work only when its item is `stopped` or not yet queued: `self_hosted` work on its environment's queue, `cloud` work on the runtime queue. |
| L-9 | If a work token posts anything but `user.tool_result` or `user.custom_tool_result` for its session's unanswered calls, then the API shall refuse it. |
| L-10 | If a work token reads a file, skill or memory store other than its session's files, its agent's skills and its session's memory stores, then the API shall refuse it. |
| L-11 | If a work token writes a memory store its session attaches `read_only`, then the API shall answer 403. |
| L-12 | If a work token calls after its item is `stopped`, then the API shall answer 401. |

## 4. Compaction

Decision D31; evidence C1 to C5.

| ID | Requirement |
|---|---|
| CP-1 | The loop shall estimate a thread's prompt size as the previous model call's input, cache read, cache creation and output tokens plus one token per 4 bytes of the events appended since, with no token-counting call. |
| CP-2 | The loop shall clear no tool result from a thread's prompt: each result stays in every later prompt, capped (CP-3), until the thread compacts (CP-4), so that each call's prompt extends the last one and the provider's prompt cache holds. |
| CP-3 | The loop shall cap each tool result at `tool_output_token_limit` (`AGENTD_TOOL_OUTPUT_TOKEN_LIMIT`, default 16,000 tokens) when it appends the result to the prompt, marking the cut; the stored event stays whole. |
| CP-4 | When a thread's estimated prompt passes 80% of the model's window, the loop shall run a compaction step for that thread before its next turn. |
| CP-5 | The loop shall run a compaction only between turns, while the thread has no tool call waiting for its result, as the thread's own step (S-2), so that a thread has at most one compaction running. |
| CP-6 | A compaction step shall summarise from the thread's latest checkpoint and the events after it, never the whole log, keeping the user's messages verbatim newest first up to 20,000 tokens (the message that overflows truncated), and for an Anthropic model only as many as fit the Messages API's 16,384-character `instructions` limit (C1), and the last 2 turns, and asking for the goal, constraints, decisions, files touched, open todos, unresolved errors and next steps. |
| CP-7 | Where the thread's model is an Anthropic model, the compaction step shall call it with the main loop's system prompt and tools, beta `compact-2026-09-04` and `"compaction": {"type": "summarize"}` carrying CP-6's instructions, and every later call of the thread shall send the returned `compaction` block back unmodified, first in `messages`, with the `compact-2026-09-04` beta header (C1). |
| CP-8 | Where the thread's model is not an Anthropic model, the compaction step shall call it with the main loop's system prompt and tools and a handoff prompt carrying CP-6's instructions, and put the summary first in the thread's later prompts. |
| CP-9 | When a compaction step finishes, the loop shall append `agent.thread_context_compacted` as the thread's checkpoint, holding the summary, the last event it covers and the model that wrote it, unique per thread and covered event; the API shall serve the event with live's fields only, and no event is deleted. |
| CP-10 | If a compaction call fails or returns no summary, then the loop shall make the thread's next model call with the whole prompt, each tool result capped (CP-3), and run the compaction again before the model call after it while CP-4's threshold is still passed. |
| CP-11 | If a compaction request would be larger than the window, then the loop shall leave the oldest model calls after the checkpoint out of that request, before the call and with no retry, until it fits or only its latest model call is left. |
| CP-12 | When a thread's latest checkpoint was written by another model, the loop shall compact again before the thread's next turn. |
| CP-13 | The loop shall take each model's window from its provider's model list, read once per process: Anthropic's `GET /v1/models/{id}` `max_input_tokens` (C4) and OpenRouter's `GET /api/v1/models` `context_length` (D42), with no setting that overrides it. |

## 5. Files for workers

| ID | Requirement |
|---|---|
| FO-1 | When a session's work token downloads a file its session mounts, the API shall serve its content, which no API key can download. |
| FO-2 | When a session's work token uploads a file with `scope_id` set to its session, the API shall keep it as that session's downloadable output, listed by `files.list(scope_id=...)`. |
| FO-3 | If a session's work token deletes a file other than its session's outputs, then the API shall answer 404. |

## 6. Scheduled work and the change feed

Decisions D12 and D50 to D53.

| ID | Requirement |
|---|---|
| K-1 | When a deployment write changes its schedule (a create, pause, unpause or archive, or a fire's run error that pauses or archives the deployment, MC-19 among them), the API shall write the change to `schedule_outbox` in that write's transaction, removing the row again in the same transaction, so that the change lives on in the WAL only. |
| K-3 | The change feed shall hand each schedule change to the scheduler sink in commit order, one replica at a time. |
| K-4 | Narrowed by DS-11 of the [durable scheduler](../durable-scheduler/requirements.md): a change refused as invalid is passed over. If the scheduler sink cannot apply a schedule change because it is unavailable, then the change feed shall hold that stream until the change applies. |
| K-5 | If a schedule change does not decode, then the change feed shall log it at `ERROR` and pass over it. |
| K-2 | The scheduler shall keep one `schedules` row per target in Postgres as its built-in sink. |
| K-9 | Superseded by DS-1, DS-2 and DS-4 of the [durable scheduler](../durable-scheduler/requirements.md). The scheduler shall claim the due `schedules` rows every 10 s on each replica with `FOR UPDATE SKIP LOCKED`, moving each to its next time in that transaction and firing it after the commit. |
| K-6 | Superseded by DS-8 of the [durable scheduler](../durable-scheduler/requirements.md). If a fire is more than a minute late, then the scheduler shall skip it and move the schedule to its next time, with no backfill. |
| K-7 | Narrowed by DS-4, DS-5, DS-7, DS-8, DS-9 and DS-15 of the [durable scheduler](../durable-scheduler/requirements.md): a repeated arrival of a fire runs no second time while its claim is kept (DS-15, 30 days after its occurrence); after the claim is deleted, a repeated delivery that arrives before the following occurrence is due (DS-8) runs its handler again, and the deployment's run and session ids, derived from the occurrence, keep it to one run and one session. A fire whose lease ran out or that failed with an infra failure runs again until it records a run or its following occurrence is due (DS-8). Claims `take` wrote before the durable scheduler follow `main`'s rules (its plan, commit 4): a redelivered external fire fills in an unfinished one and runs it once. When a fire arrives, from the built-in scheduler or from the feed's `agentd.fires`, the scheduler shall claim it in `fire_claims` by its target and time before its handler runs, so that a repeated delivery runs no second time while its claim is kept. |
| K-8 | Superseded by DS-4 to DS-6 of the [durable scheduler](../durable-scheduler/requirements.md). If a claimed fire is not done within 15 minutes, then the scheduler shall let the next delivery of it take it over, up to 3 runs, and then drop it with an `ERROR` log line. |
| CH-1 | The change feed shall read the committed inserts of `schedule_outbox` and `webhook_deliveries` from Postgres's WAL with one Debezium Server instance, its offsets in Postgres. |
| CH-2 | Where `AGENTD_KAFKA_BROKERS` is set, agentd shall read each topic of the feed in the consumer group `agentd.<topic>` and commit a record's offset once its handler succeeds, retrying a failed record in place. |
| CH-3 | Where `AGENTD_KAFKA_BROKERS` is unset, agentd shall read the feed from Valkey Streams in the consumer group `agentd`, and trim each stream once a minute below the oldest entry a group still needs. |
| CH-4 | agentd shall handle each change of the feed idempotently, since the feed delivers at least once. |
| CH-5 | agentd shall do an action's own effects in its request, and take only after-effects (schedule changes, webhook deliveries) from the change feed (D53). |

## 7. MCP servers

Decisions D26, D27 and D32; evidence B9 to B14, B17, B18, B22.

| ID | Requirement |
|---|---|
| MC-1 | When a session's agent lists an MCP server (`mcp_servers`, `type: "url"`), the loop shall connect to its `url` from agentd, never from a worker. |
| MC-2 | The loop shall authenticate to an MCP server with the `mcp_oauth` or `static_bearer` credential whose `mcp_server_url` equals the server's `url`, taken from the first vault in the session's `vault_ids` that holds one. |
| MC-3 | If no credential in the session's vaults matches a server, then the loop shall connect unauthenticated. |
| MC-28 | If an MCP server answers 401 to an `initialize` or a `tools/call` that carried a credential, then the loop shall send that request once more with no `Authorization` header, as live does (B31). |
| MC-4 | If an MCP server refuses the loop's authentication at `initialize`, after MC-28's resend where it applies, then the loop shall record `session.error` with `mcp_authentication_failed_error` (`mcp_server_name`, `message`, `retry_status`) and let the session continue, with live's message: `MCP server '<name>' initialize failed: no credential is stored for this server URL \u2014 check that the agent's MCP server URL matches the URL in the vault` when no vault credential matches the server's URL (B27), and `MCP server '<name>' initialize failed: server rejected the static bearer token \u2014 verify the credential value` when the server refuses a `static_bearer` credential (B31; a refused `mcp_oauth` credential is open, B32). |
| MC-5 | If the loop cannot connect to an MCP server, then the loop shall record `session.error` with `mcp_connection_failed_error` and let the session continue. |
| MC-14 | When an MCP connection has failed, the loop shall not retry it in the same turn, and shall retry it on the session's next `session.status_idle` to `session.status_running` transition (B18). |
| MC-6 | The loop shall read a credential's secret from the secret store through agentd's `SecretStore` once in each step that connects to its server or calls one of its tools, with no cache across steps, so that a rotated, archived or deleted credential applies from the next step (D27, D32). |
| MC-7 | When an `mcp_oauth` credential's access token has expired and it carries a `refresh` block, the loop shall claim the refresh with one guarded UPDATE of the credential row (matching the `updated_at` it read, and only when that is more than 30 s old), then call the block's `token_endpoint`, then store the new token in the secret store, then record the new expiry in the row. |
| MC-20 | If an expired token's credential row has `updated_at` less than 30 s old, then the loop shall end its step and run it again 1 s later, with no further read. |
| MC-23 | If the loop's refresh claim matches no row, then the loop shall re-read the credential's row and secret and use the stored token when it has not expired, and otherwise end its step and run it again 1 s later. |
| MC-24 | When the model calls an MCP tool whose evaluation is `allow`, the loop shall commit `agent.mcp_tool_use` with that step and keep the session on the step queue, so that the next step calls the tool. |
| MC-25 | When a step starts with an unanswered `agent.mcp_tool_use` that is allowed, by its evaluation or by a `user.tool_confirmation`, the loop shall call that tool and commit its `agent.mcp_tool_result` in that step with no model call, keeping the session due for the next step, unless MC-26 applies or the call was already sent ([agent-gaps](../agent-gaps/requirements.md) AG-21). |
| MC-27 | If an `mcp_oauth` refresh's `token_endpoint`, or a redirect it answers with, resolves to a loopback, private or link-local address, then the loop shall not call it and shall treat the refresh as failed (MC-21, H-5). |
| MC-26 | If an allowed MCP tool call fails, then the loop shall record `agent.mcp_tool_result` with `is_error` true and live's content, record no `session.error` for the call, and keep the server usable for later calls in the turn, so that no allowed call stays unanswered: `upstream server error (HTTP <code>)` for a server that answers with an error status other than 401 (B27); `upstream server error (HTTP 502)` for a call its server does not answer within 125 s (B31); and `MCP server '<name>' authentication failed: server rejected the static bearer token \u2014 verify the credential value. The tool is unavailable until the server is re-authorized.` for a `static_bearer` credential the server refuses with 401 after it connected, again after MC-28's resend (B31; a call that cannot reach its server, or whose `mcp_oauth` token cannot be refreshed, is open, B32). |
| MC-21 | If a refresh fails, then the loop shall record `session.error` with `mcp_authentication_failed_error` and let the session continue (B17). |
| MC-8 | When the model calls an MCP tool, the loop shall record `agent.mcp_tool_use` (`name`, `input`, `mcp_server_name`, the permission evaluation from the agent's `mcp_toolset` configuration) and `agent.mcp_tool_result` (`mcp_tool_use_id`, `content`, `is_error`). |
| MC-9 | The loop shall never write a credential's secret into an event, a log line, an output or a work item. |
| MC-10 | If a session's environment has `limited` networking with `allow_mcp_servers` false and an MCP server's host is not in `allowed_hosts`, then the loop shall not connect and shall record `mcp_connection_failed_error`, since the session error types have no egress-blocked error (B14). |
| MC-11 | If an MCP server's URL, or a redirect it answers with, resolves to a loopback, private or link-local address, then the loop shall not connect and shall record `mcp_connection_failed_error`. |
| MC-12 | When an MCP tool call's permission evaluation is `ask`, the loop shall write `agent.mcp_tool_use` and idle the session `requires_action`, call the server only after a `user.tool_confirmation` that allows it, and record an `is_error` `agent.mcp_tool_result` on a deny. |
| MC-13 | The loop shall keep each MCP server's `Mcp-Session-Id` and tool list per agentd session and server in Postgres (`mcp_connections`), and send `initialize` and `tools/list` only when it reconnects (MC-15). |
| MC-15 | The loop shall reconnect to an MCP server when no connection is stored, when the server answers 404 to the stored `Mcp-Session-Id`, or when the credential's `updated_at` differs from the one the connection was made with. At a turn's start it shall keep each open connection and connect again only the servers whose connection failed (MC-14, B27). |
| MC-16 | When a server sends `notifications/tools/list_changed` in a response, or the loop reconnects, the loop shall list the server's tools again and store the new list. |
| MC-17 | The loop shall never use one session's `mcp_connections` row for another session or workspace. |
| MC-22 | When a session is deleted, the API shall delete its `mcp_connections` rows in the commit that deletes the session row. |
| MC-18 | When a deployment fires, the API shall check each MCP server host of the deployment's agent against the environment's networking as MC-10 does, before it creates the session. |
| MC-19 | If a deployment fire's MCP host check fails, then the API shall create no session, record the run with `mcp_egress_blocked_error`, and pause the deployment with `paused_reason` `{"type": "error", "error": {"type": "mcp_egress_blocked_error", ...}}` (B22). |
| H-5 | If an `mcp_oauth` refresh fails, then the API shall send the `vault_credential.refresh_failed` webhook to the organization's configured endpoints. |
| H-6 | When a vault or a credential is created, archived or deleted, the API shall send live's lifecycle webhook to the organization's configured endpoints (`vault.created`, `vault.archived`, `vault.deleted`, `vault_credential.created`, `vault_credential.archived`, `vault_credential.deleted`), with live's data, including `vault_id` on credential events, one `vault_credential.archived` for each credential a vault's archive archives (B29), and one `vault_credential.deleted` for each credential a vault's delete deletes, archived ones included (B30). |

## 8. Vaults

Decision D29; evidence B15 to B17, B23.

| ID | Requirement |
|---|---|
| VA-1 | If a session update sets `vault_ids`, then the API shall answer 400 `invalid_request_error` with live's message (B15). |
| VA-2 | If a session create names a vault that is archived or not in its workspace, then the API shall refuse it with live's status and message. |
| VA-3 | When a vault is archived, the API shall archive each of its unarchived credentials and purge their secrets, so that a running session keeps running, resolves no MCP credential from that vault from its next step, and gets no `environment_variable` value from it within 5 minutes on Cloudflare (CF-6), and a new session that names the vault is refused (VA-2, B16). |
| VA-4 | If a credential update changes an `mcp_oauth` credential's `token_endpoint`, then the API shall refuse it with live's status and message (B17). |
| VA-5 | When a credential update sets a new `access_token` without `expires_at`, the API shall keep the stored expiry (B17). |
| VA-6 | When `mcp_oauth_validate` is called for an `mcp_oauth` credential, the API shall send `initialize` to its `mcp_server_url` with its access token and answer `vault_credential_validation` with `valid` on success, `invalid` when the server answers 401 or 403, and `unknown` otherwise, with `validated_at` (B23). |
| VA-7 | When a credential is created in a vault, the API shall lock the vault's row for share in the transaction that inserts the credential, and refuse the create when the vault is archived or gone (D40). |
| VA-8 | When a vault is archived or deleted, the API shall lock its row for update before it changes the vault's credentials, so that no credential is created in a vault being archived or deleted (D40). |
| VA-9 | If a credential create names an MCP server URL that an unarchived MCP credential in the vault already holds, of either type, then the API shall answer 409 `invalid_request_error` "A credential already exists for this MCP server URL." (D56). |
| VA-10 | If a credential create names a `secret_name` that an unarchived `environment_variable` credential in the vault already holds, then the API shall answer 409 `invalid_request_error` "A credential already exists for this environment variable." (D56). |
| VA-11 | The API shall serve each credential with `"type": "vault_credential"`, give new credentials `vcrd_` ids, and accept a stored `cred_` id (D58). |

## 9. Webhooks

| ID | Requirement |
|---|---|
| H-1 | When a session's status changes to running, idle or terminated, or a step's commit writes `session.status_running`, the API shall send each enabled endpoint configured for its organization live's body (`whe_<32 hex>`, six-digit `created_at`, `data: {type, id, organization_id, workspace_id}`) for the status the session has after that change, one delivery per endpoint per commit (D64). |
| H-2 | The API shall sign deliveries with Standard Webhooks and send `user-agent: Claude-Platform`. |
| H-3 | If a delivery is not answered 2xx, then the API shall retry it twice about 31 s apart, re-signed, then drop it. |
| H-4 | The API shall keep each delivery in Postgres from the commit of the change it reports, and the change feed shall hand each new delivery row to a sender, including a sender started after the row was written. |
| H-7 | The API shall read each organization's webhook endpoints and their signing secrets from Postgres, where only `agentd webhook-endpoints` writes them, and shall sign each delivery with every secret of its endpoint (D49). |

## 10. Environment-variable credentials and conformance

Decisions D25, D28, D36 and D63.

| ID | Requirement |
|---|---|
| EV-1 | Superseded by EV-5. When the API hands out a `cloud` session's work item, it shall set the work secret's `environment_variables` to one entry per unarchived `environment_variable` credential in the session's vaults, keyed by `secret_name` (the first vault in `vault_ids` wins, B10), whose value is the credential's placeholder; for a `self_hosted` session it shall set `environment_variables` to an empty object. |
| EV-2 | Superseded by D63: a placeholder is unsigned. The API shall sign each placeholder with the first key of `AGENTD_PLACEHOLDER_KEYS`, carrying that key's id, over the session, workspace, vault and credential ids (D59). |
| EV-3 | The API shall never put a credential's value in the work secret, an event, a log or a response. |
| EV-4 | The API shall tag each `environment_variable` credential's secret `credential_type=environment_variable` when it creates the secret, and `agentd vault-secrets tag` shall tag the existing ones, so that the swap's AWS policy reaches those secrets only. |
| EV-5 | When the API hands out a `cloud` session's work item, it shall set the work secret's `environment_variables` to one entry per unarchived `environment_variable` credential in the session's vaults, keyed by `secret_name` (the first vault in `vault_ids` wins, B10), whose value is `agentd-ph-<credential id>`, and `HTTPS_PROXY` to `AGENTD_PROXY_URL_TEMPLATE` filled with the names of the session's workspace and environment (D63); for a `self_hosted` session it shall set `environment_variables` to an empty object. |
| EV-6 | If `AGENTD_PROXY_URL_TEMPLATE` does not name both `{workspace}` and `{environment}`, then agentd shall refuse to start, naming the variable (D63). |
| J-1 | The `sdk` CI job shall run the official Java SDK (`com.anthropic:anthropic-java` 2.52.0) against agentd with only the base URL changed, covering the TypeScript suite's cases the Java SDK can express (Out of scope names the rest). |

## 11. `agentd-worker`'s side

Built in `agentd-worker`'s repository (D6) and recorded here so both sides build to one contract. agentd pushes
nothing to `agentd-worker` and has no setting naming a launcher (D38).

Every launcher with secret injection on:

| ID | Requirement |
|---|---|
| EG-1 | When the launcher starts a sandbox, it shall set each `environment_variables` entry of the work secret as an environment variable, so the sandbox sees the placeholder and never the value. |
| EG-3 | When a request to a host in the credential's `allowed_hosts` carries a valid placeholder in a location its `injection_location` allows, the swap shall attach the credential's value from its sealed secret and send the request. |
| EG-4 | If a request carries a placeholder for a host outside the credential's `allowed_hosts`, or in a location its `injection_location` does not allow, then the swap shall send the request with the placeholder unchanged, attaching no value, as live does (B28). |
| EG-5 | Superseded by D63: a placeholder carries no signature or session. If a placeholder's signature fails or its session is not the calling session, then the swap shall send the request with the placeholder unchanged, attaching no value. |
| EG-11 | Where the swap knows the calling session (the Cloudflare Durable Object, CF-5, and the AWS egress proxy, EG-2), if a placeholder names a credential outside that session's vaults, then the swap shall send the request with the placeholder unchanged, attaching no value. |
| EG-7 | If the swap needs a value it cannot read (Secrets Manager unreachable, the credential gone) and holds no unexpired copy, then it shall refuse the request (fail closed). |
| EG-8 | The swap shall log a credential's id and a fingerprint, never its value. |
| EG-10 | Where its operator turns secret injection on, the swap shall apply EG-3, EG-4, EG-7, EG-8 and EG-11; our `cloud` deployment turns it on, and it is off by default. |

The optional AWS egress proxy (Fargate and EC2 launchers):

| ID | Requirement |
|---|---|
| EG-2 | The proxy shall take the calling session from `Proxy-Authorization: Basic <session id>:<sessions_token>`, checked with `GET /v1/sessions/{id}` and that token, cached at most 60 s per token digest. |
| EG-6 | The proxy shall read a value from Secrets Manager for each request and keep no copy between requests, so that a rotated value applies on the next request. |
| EG-9 | Superseded by D63: there is no placeholder key ring. The proxy shall run as its own service with an IAM role allowed only `secretsmanager:GetSecretValue` on secrets tagged `credential_type=environment_variable` and `kms:Decrypt` through Secrets Manager only, and take the placeholder key ring (`AGENTD_PLACEHOLDER_KEYS`, D59) from its environment; the sandbox task role holds no secret permission. |

The Cloudflare launcher (our `cloud`, D38):

| ID | Requirement |
|---|---|
| CF-1 | When our runtime poller (`ant beta:worker poll --on-work`, on a small always-on task beside agentd) receives a work item, its `--on-work` command shall hand the item to the Cloudflare launcher Worker over HTTPS, signed with an HMAC key the two share, and the Worker shall start the session's container through `getByName(session_id)`. |
| CF-2 | The container shall run the official `EnvironmentWorker` unchanged (`handle_item()`), from a fresh disk, with no warm pool, stopping after `sleepAfter` (default 10 min) idle; `limited` networking sets `enableInternet = false` and `allowedHosts`, which always holds the host of the work secret's `api_base_url`, the worker's route to its session; `unrestricted` sets `enableInternet = true` with no `allowedHosts`. |
| CF-8 | While a session's container runs, its `EnvironmentWorker` shall be the only process that heartbeats, stops or answers the session's work item; the Durable Object and the launcher Worker shall never call `work.heartbeat` or `work.stop` or send session events. |
| CF-9 | The launcher shall keep the environment key outside the container: the container receives only the item's `ANTHROPIC_WORK_ID`, `ANTHROPIC_ENVIRONMENT_ID`, `ANTHROPIC_SESSION_ID` and `ANTHROPIC_WORK_SECRET` (whose `sessions_token` `handle_item()` uses, A1) and the placeholders. |
| CF-11 | The launcher shall read an environment's networking with the runtime key (W-14, W-22), which the launcher Worker holds as a Worker secret, cache it for `networking_cache_seconds` (default 60), and apply the cached value when a container starts; a running container keeps the networking it started with (B26). |
| CF-12 | If the launcher cannot read an environment's networking, then the session's Durable Object shall start no container, retry the read on a storage alarm with backoff for up to 10 minutes, and then stop the work item with `work.stop`, using the runtime key (W-14) the launcher Worker holds as a Worker secret (CF-11), so that no sandbox ever starts unrestricted; the session then waits on its tool call until a `user.interrupt` ends it (L-6). |
| CF-10 | Superseded by D63: there is no placeholder key ring. If the launcher Worker holds no placeholder key ring (`AGENTD_PLACEHOLDER_KEYS`, a Worker secret, D59), then the session's Durable Object shall refuse every request that carries a placeholder (fail closed) and pass the others under CF-2's networking. |
| CF-3 | The session's Durable Object shall stage the session's mounted files into the container from `GET /v1/files/{id}/content` with the work token (FO-1) before the worker starts, and upload outputs with `files.upload` scoped to the session (FO-2) when the session finishes a turn and at exit, through `@cloudflare/sandbox`'s `Files`. |
| CF-4 | The Durable Object shall back `/workspace` up to R2 with `@cloudflare/sandbox`'s `DirectoryBackup` when the session finishes a turn and at exit, and restore it on the next start; where that is unavailable, it shall save a tar of `/workspace` to `agentd-worker`'s bucket through a presigned URL instead. |
| CF-5 | The Durable Object's outbound handler (`interceptHttps = true`, the container trusting Cloudflare's ephemeral CA at start) shall apply EG-3, EG-4 and EG-11 to every HTTP request on port 80 and HTTPS request on port 443 of the container; traffic on other ports or protocols is not intercepted, so under `limited` networking the network refuses it and under `unrestricted` a placeholder in it reaches its host unchanged (G5, G10). |
| CF-6 | The Durable Object shall keep each value in its memory for at most 5 minutes, never in Durable Object storage, and drop them on eviction and at session end, so that a rotated, archived or deleted credential applies within 5 minutes. |
| CF-7 | The handler shall read Secrets Manager with `aws4fetch` and one AWS access key held as a Worker secret, never inside the container, belonging to an IAM user allowed only `secretsmanager:GetSecretValue` on secrets tagged `credential_type=environment_variable`, `kms:Decrypt` through Secrets Manager only, and only from Cloudflare's published IP ranges (`aws:SourceIp`); the key is rotated every 90 days. |

Tests in `agentd-worker`'s plan include: a session with built-in calls runs to `end_turn` against agentd while
agentd records heartbeats for its work item from one client only (CF-8); `env` run by the agent shows no
`sk-ant-oat01-` value (CF-9); with the networking read failing, no container starts and the item reads `stopped`
(CF-12, a read that recovers within 10 minutes starts the container); a placeholder for a credential outside the session's vaults is sent unchanged, with no value attached (EG-11); with one credential
unreadable, only the requests carrying its placeholder are refused (EG-7); in the Fargate fleet, `env` run by the agent shows no `sk-ant-oat01-` value (FL-1); on an idle fleet at `warm_buffer` 0, one queued item starts one task (FL-2).

The Fargate launcher's fleet (D33):

| ID | Requirement |
|---|---|
| FL-1 | The fleet shall be an ECS service of identical tasks, each serving one session and exiting, so no container serves two sessions; a poller container in the task holds the environment key, takes one work item, and passes only its `ANTHROPIC_WORK_ID`, `ANTHROPIC_ENVIRONMENT_ID`, `ANTHROPIC_SESSION_ID` and `ANTHROPIC_WORK_SECRET` to the worker container. |
| FL-2 | A job shall publish, every 60 s, the backlog per running task: queued plus active plus `warm_buffer` (default 0) from `GET /v1/environments/{env}/work/stats`, divided by the service's running tasks, and target tracking shall hold it at 1; while no task runs and the backlog is above 0, the job shall set the service's desired count to the backlog, since target tracking cannot scale from zero (Q6). |
| FL-3 | A task serving a session shall set ECS task scale-in protection and clear it when done (Q3). |

## Industry practice

| Pattern | Source | Here |
|---|---|---|
| A server-side agent loop with remote tool execution | Anthropic Managed Agents: the loop on the server, `EnvironmentWorker` runs tools and posts results | Followed, with the one files departure below. |
| A job queue in Postgres claimed with `FOR UPDATE SKIP LOCKED` | Postgres docs (`SELECT … FOR UPDATE SKIP LOCKED`); queues built on it: Que, GoodJob, Oban, pg-boss, River | Followed for the step queue, the work queue and schedules. |
| Durable execution: state in a log, each step replayable | Temporal (workflow history replayed by any worker), AWS Step Functions | Followed: the event log is the history; a step derives its action from it, so a rerun is safe; an MCP call already sent is not sent again (agent-gaps AG-21). |
| A lease with an expiry instead of a held connection or lock | The SRE review of 2026-11-06; Temporal activity timeouts | Followed; a commit checks its claim is still its own. |
| Fan-out by signal, data from the source of truth | Common pub/sub notify-then-read designs | Followed with Valkey signals and log reads. |
| Context management: summarise a long conversation, keep the raw log | Anthropic compaction (C1); Codex (C5); clearing old tool output first, as Anthropic context editing does (C3) | Followed for summaries (D31): at 80% of the window with no fixed cap, below Codex's 90% (C5). Clearing is not followed: it changes the prompt's prefix from call to call, so the provider's prompt cache misses (D31). |
| Admitting work by a worker's resource use, not a fixed count of slots | Temporal's resource-based worker tuner | Followed (S-8): a worker claims steps while its memory is under its target. |
| Credentials attached at egress, outside the sandbox | Live `cloud` (B19); Cloudflare outbound handlers (G5) | Followed for our `cloud` (D25, D38). |
| A per-session sandbox Durable Object with an outbound egress hook and R2 backups | Cloudflare's `claude-managed-agents` template (G9) | Followed and credited (D38); it differs where the template departs from live (CF-8, CF-9). |
| Single-use workers scaled on queue depth | ECS target tracking on backlog per task, with task scale-in protection (Q3) | Followed for the Fargate launcher and the loop workers (D33). |
| Envelope encryption for per-tenant secrets at scale | AWS KMS data keys (Q2) | The scale-up path behind `SecretStore`, with its trigger (D30). |
| A transactional outbox read from the WAL | Debezium's outbox pattern; Standard Webhooks, Svix and Stripe for deliveries | Followed for schedule changes and webhook deliveries (D50 to D52). Retries depart from Svix's exponential backoff: two retries about 31 s apart, because live does that (H-3). |
| Durable timers with a misfire policy, and an idempotent fire inbox | Quartz JDBC JobStore; Kubernetes CronJob `startingDeadlineSeconds` | Followed: `schedules` rows are the timer, a fire more than a minute late is skipped, and `fire_claims` runs each fire once (D50). |
| Configuration and keys from the environment | Twelve-Factor III | Followed for agentd's keys (D59). Webhook endpoints are data, not configuration: they live in Postgres (D49). |
| The app exports metrics; alarms belong to the infrastructure | OpenTelemetry vendor-neutral export | Followed (D54). |

Departures from live: one.
- A session's work token reads its session's mounted files and saves its outputs through the existing files
  endpoints (FO-1, FO-2; decision D24). Live refuses this; Anthropic stages files inside its own `cloud` sandboxes.
  Why: agentd holds no container code (D5) and `agentd-worker` speaks only the public API (D6), so its launchers can
  stage a session's files only through the files endpoints.

Beside live, where agentd serves what live does not: models other than Anthropic's compact with a Codex-style handoff
prompt (CP-8) instead of Anthropic's compaction block, which only Anthropic's API returns. The Cloudflare swap's
5-minute value cache (CF-6) stays within live's "re-resolved periodically" (B12) and is recorded as an accepted risk
under SRE.

## Plan of PRs

One stack with `gh stack`: one spec PR, one cleanup PR (the 200-line rule), one production-safe migration PR, the
work API, a migration PR for the runtime key's two `work_items` indexes (V12), the event log and the loop each in a
PR, then one PR for the rest (D43): compaction, MCP and vaults,
schedules and webhooks, the removals, conformance and docs, with its own splits and migrations. agentd is not
deployed (D45), so each PR merges on green CI and a local replay (Rollout). Migration numbers are taken at merge time.
"Reuses" names work already written on local branches.

| # | PR | Kind | Parts | Requirements | Reuses |
|---|---|---|---|---|---|
| 1 | This spec | spec | P0 | all | |
| 2 | Make room: store settings, vault credentials and deployment run errors get their own files | cleanup | X1, X2, X3 | none (makes room) | |
| 3 | Migrations: `work_items`, `environment_keys`, `loop_steps`, `mcp_connections`, `schedules`, `webhook_deliveries`, the checkpoint and archived-session indexes | migration | W2m, W6m, Sm, MCm, Km, Hm, CPm, E4m | E-2, W-2, W-13, S-1, S-2, MC-13, K-2, H-4, CP-9 | |
| 4 | Work API for the official worker: work items in Postgres, live's work secret with `cloud` placeholders, environment keys and the runtime key, work-token scopes, files for workers | code | W3 to W5, EV1, W7 to W9, L6, FO1 | W-2 to W-13, W-15 to W-19, W-21 to W-23, EV-1, EV-3, EV-4, L-9 to L-12, FO-1 to FO-3 | branches `environment-keys`, `harness-memory-stores`; PR #44's token scoping tests and files session paths |
| 4a | Migration: the runtime key's `work_items` indexes `(queue, session_id)` and `(queue, created_at desc)` (V12) | migration | W2m's V12 indexes | W-16, W-17 (the runtime key's reads of its queue) | |
| 5 | Event log and streams: ordered stamping, Valkey fan-out, the jittered fallback, overload refusal, the read replica, retention | code | F1, F2, F3, E4 | F-1 to F-5, E-2 to E-4 | `update_processed_at` (PR #44) |
| 6 | The loop: the engine restored, the step queue with claims and leases, the two roles, model limits and retries, the account-wide limiter, every session on the loop | code | L1 to L5, S1, S2, M1, L7 | S-1 to S-8, R-1, R-2, M-1 to M-4, L-1 to L-8, L-13 to L-18 | branch `self-hosted-work` |
| 7 | The rest, one PR (D43): compaction; MCP and vaults; thinking and the grader; schedules and webhooks through the change feed; the keys from the environment; the removals; the Java SDK, metrics and docs | code, with migrations V13 to V15 | CP0 to CP3, TH1, GR1, W1, MC1 to MC3, VA1, K1, H1, RM1 to RM3, J1, SRE | CP-1 to CP-13, MC-1 to MC-28, VA-1 to VA-11, L-21 to L-23, K-1 to K-9, CH-1 to CH-5, H-1 to H-7, F-6, W-1, W-14, W-20, W-24 to W-26, EV-2, M-5, J-1 | |

8 agentd PRs including the spec. `agentd-worker` (its own repository, D6) builds section 11 in 3 PRs: the image with
the official `EnvironmentWorker`, the Docker launcher and file staging; the Cloudflare launcher (CF-1 to CF-9, CF-11 and CF-12 with
EG-1, EG-3, EG-4, EG-7, EG-8, EG-10, EG-11); the optional Fargate and EC2 launchers with the AWS egress proxy and the fleet
(EG-2, EG-6, FL-1 to FL-3).

### Per-PR detail

Each PR below is built from parts; each part lists its files, its statements per operation (sql-transactions rule 1), and its tests. A part's label (W1, MC2) names it wherever the spec refers to it. Database tests
are gated by `AGENTD_PG_TESTS`, as today.

#### PR 2. Make room

Every production file over 200 lines that a later PR changes is split here first, with no behaviour change: the standing 200-line rule wants this as a separate cleanup PR stacked before the change.

- **X1.** `config/store.rs` takes the store settings out of `api/src/config.rs`, as the 2026-11-06 plan has it.
- **X2.** `vaults/src/store.rs` splits its port in two: `VaultStore` (vault rows) and `VaultCredentialStore`
  (credential rows and their secrets), both implemented by the one Postgres store, so the vault aggregate keeps one
  repository. The credential operations move from `vaults/src/service.rs` (304 lines) to `vaults/src/credentials.rs`
  and from `store-postgres/src/entities/vaults.rs` (295 lines) to `entities/vault_credentials.rs`; every file ends
  under 200 lines. No statement changes. Tests: the existing vault and credential suites, unchanged, pass.
- **X3.** `deployments/src/run_error.rs` (new) takes `RunError`, `RunErrorKind`, `PausedReason` and
  `classify_fire_error` from `types.rs` (318 lines) and `service.rs` (308 lines), and the after-fire bookkeeping
  (auto-archive on `agent_archived`) from `service.rs` as `apply_run_error(&mut Deployment, &RunError)`. No
  behaviour change; the deployment suites pass unchanged.

#### PR 3. Migrations

Every table and index of the plan ships here, production-safe, except V12's two `work_items` indexes (W2m), which ship in PR 4a, and PR 7's own migrations (V13 `schedule_outbox`, V14 `fire_claims` with the drop of `deployment_claims`, V15 `admin_keys`), which ship in PR 7 (D43). New tables only, unused until their PR's code ships; indexes on existing tables are built `CONCURRENTLY` in their own migration files.

- **W2m.** `create table work_items (workspace_id, session_id, org_id, environment_id, queue, state, metadata,
  created_at, acknowledged_at, started_at, latest_heartbeat_at, last_heartbeat, lease_until, handed_out_at,
  stop_requested_at, stopped_at, actor, request_id, primary key (workspace_id, session_id))`; indexes
  `(queue, created_at) where state = 'queued'` and `(workspace_id, environment_id, created_at desc)`. `actor` and
  `request_id` default from the connection settings, as every table since history PR #41. Also the index
  `(environment_id) where queue = 'runtime'` for W9. The runtime key's reads by session and newest first use
  `(queue, session_id)` and `(queue, created_at desc)`, built `CONCURRENTLY` in V12, in PR 4a.
- **W6m.** `create table environment_keys (environment_key_id, org_id, workspace_id, environment_id, name,
  key_digest unique, partial_key_hint, created_at, revoked_at)`.
- **Sm.** `create table loop_steps (workspace_id, session_id, thread_id default '', due_at, wakes, lease_owner,
  lease_until, attempts, primary key (workspace_id, session_id, thread_id)) with (fillfactor = 70, autovacuum_vacuum_scale_factor = 0.01,
  autovacuum_analyze_scale_factor = 0.02, autovacuum_vacuum_cost_limit = 2000)`, since every step updates and
  deletes its row; `thread_id` `''` is the session's own step (V26); partial index on `due_at` where `lease_until is null`; index on `lease_until`.
- **E4m.** In its own file: `create index concurrently sessions_archived_at on sessions ((doc->>'archived_at'),
  session_id) where doc->>'archived_at' is not null`, for E4's walk.
- **Km.** `create table schedules (target, workspace_id, spec, next_fire_at, paused, primary key (target))`; index on
  `next_fire_at` where not paused.
- **Hm.** `webhook_deliveries` (the configured endpoint's key and URL, body, attempt, `next_attempt_at`,
  `claimed_until`, `delivered_at`, `dropped_at`).
- **MCm.** `create table mcp_connections (workspace_id, session_id, server_url, mcp_session_id, tools jsonb,
  credential_updated_at, connected_at, actor, request_id, primary key (workspace_id, session_id, server_url))`.
- **CPm.** `create unique index concurrently session_events_checkpoint on session_events (workspace_id, session_id,
  (doc->>'session_thread_id'), ((doc->'checkpoint'->>'through_seq')::bigint)) where doc->>'type' =
  'agent.thread_context_compacted'`.

#### PR 4. Work API for the official worker

- **W3.** `work/src/store.rs` (port, about 60 lines); `store-postgres/src/entities/work_items.rs` (about 180).
  Statements: queue 1 INSERT; claim, one transaction, 1 SELECT of the oldest queued item of the queue not handed out
  in 5 s `FOR UPDATE SKIP LOCKED LIMIT 1` and 1 UPDATE of `handed_out_at`; ack 1 `UPDATE … WHERE state = 'queued'
  RETURNING *`, else 1 SELECT; heartbeat 1 `UPDATE … WHERE state NOT IN ('stopping','stopped') AND
  coalesce(last_heartbeat, 'NO_HEARTBEAT') = $expected RETURNING *`, else 1 SELECT; stop 1 UPDATE; a `stopping` item past its lease
  is served as `stopped` on read (W-9), with no statement and no reaper; stats 1 SELECT with `count(*) FILTER`. Tests:
  two claims take different items; an unacknowledged item is claimable after 5 s; a stale heartbeat is refused;
  `stopping` past its lease reads `stopped`, `active` stays `active`.
- **W4.** `work/src/board.rs` removed; `service.rs` and `lifecycle.rs` call the store; `Work.id` is the session id.
  Tests: a new `AppState` on the same database serves the item (restart); `"actor":null`; `started_at` while
  queued; an archived session's item reads `stopping`; a heartbeat with no TTL is granted 300 s (W-7), with
  `desired_ttl_seconds: 45` is granted and echoed as 45 (W-21), and with `"x"` gets live's 400 (W-8); an
  `active` item with no heartbeats still reads `active` (W-10).
- **W5.** `work/src/tokens.rs` `secret()` writes live's nine keys in live's order. Test: the decoded secret's keys,
  order and types.
- **EV1.** `work/src/secret.rs` (new) builds `environment_variables` for `cloud` sessions and an empty object for
  `self_hosted` ones; `work/src/placeholder.rs` (new, removed by D63) signs placeholders with `Signer` keyed by
  W1's placeholder ring; `secrets-aws/src/name.rs` adds the
  `credential_type` tag, which `entities/vault_credentials.rs` passes for `environment_variable` credentials;
  `api/src/cli/vault_secrets.rs` (new) is `agentd vault-secrets tag`. Statements per `cloud` hand-out: 1 SELECT of the session by primary key (its `vault_ids`); 1 `SELECT *
  FROM credentials WHERE workspace_id = $1 AND vault_id = ANY($vault_ids) AND doc->'auth'->>'type' =
  'environment_variable' AND doc->>'archived_at' IS NULL`; no secret read; none for `self_hosted`. The ring is read
  once, at boot. The tag command: 1 SELECT of `environment_variable` credentials, then 1 `TagResource` each.
  Tests: the decoded secret maps each name to a placeholder that verifies for that session and fails for another;
  the first vault in `vault_ids` wins a shared name; an archived credential is left out; a `self_hosted` session's
  secret has `"environment_variables": {}`; a new `environment_variable` secret carries the tag and an MCP one does
  not (LocalStack); no credential value appears in the secret, the events or the captured logs.
- **W7.** `api-keys/src/environment.rs`, `store-postgres/src/entities/environment_keys.rs`,
  `api/src/cli/environment_keys.rs`, `api/src/edge/reach.rs` (what each scoped credential reaches),
  `edge/auth.rs` (resolution only), `work/src/routes.rs` (poll). Per request 1 SELECT by digest over every pepper's
  candidate (`key_digest = ANY($candidates)`), as for workspace keys; a runtime key is matched in memory (W-14). Tests (`api/tests/edge.rs`, `api/tests/environment_keys.rs`): one per W-13 to W-18 with live's bodies.
- **W8.** `sessions/src/service/waiting.rs`: 1 `SELECT session_events … types = ['session.status_idle'] ORDER BY …
  DESC LIMIT 1` per `POST …/events` to an idle session. Tests: refused with live's text; the four answers accepted.
- **W9.** `api/src/edge/reach.rs` (W7) allows the runtime key on `GET /v1/environments/{id}`; the environments route
  checks it with 1 `SELECT workspace_id FROM work_items WHERE environment_id = $1 AND queue = 'runtime' LIMIT 1`, then
  serves the environment from that workspace as today (1 SELECT); W2m adds the index `(environment_id) where queue =
  'runtime'`. Tests (`api/tests/environment_keys.rs`): the runtime key reads an environment with a `cloud` session;
  it gets live's 403 for an environment with none; a customer's environment key gets live's 403 for its own
  environment.
- **L6.** `api/src/edge/reach.rs` (token routes); the memory routes' guard asks sessions which stores a session
  attaches and how; every token request reads its item (1 SELECT by primary key). A work token's `POST …/events`: 1 SELECT of the
  session by key; then one transaction: 1 `SELECT pg_advisory_xact_lock(hashtext($session))`, 1 `SELECT
  session_events WHERE <session> AND (event_id = ANY($3) OR doc->>'tool_use_id' = ANY($3) OR
  doc->>'custom_tool_use_id' = ANY($3))` of the calls and the results that answer them, and 1 multi-row `INSERT INTO
  session_events … SELECT … FROM sessions s, unnest($3::text[], $4::jsonb[]) WITH ORDINALITY … WHERE <session>`,
  which inserts nothing once the session is gone; the lock is held for the check and the insert only. Every other
  append is the same `INSERT … SELECT … FROM sessions s, unnest(…) WITH ORDINALITY`, with no subquery, and 0 rows
  means the session is gone. Tests: one per L-9 to L-12; of two results sent at once for one call, only one is saved.
- **FO1.** `files/src/session.rs` (output upload, delete, download of mounted files) asking `Session::mounts`.
  Download: 1 SELECT of the session, 1 SELECT of the file, 1 object GET. The grader reads a rubric file in the loop,
  server side, so no worker downloads it. Tests (`api/tests/session_token.rs`): its own mounted file is served;
  another session's file is refused; a file not mounted in its session is refused; an upload is scoped to its
  session and absent from another session's `files.list(scope_id=...)`; deleting another session's file or a
  mounted input answers 404 (FO-3).

#### PR 5. Event log and streams

- **F1.** `entities/session_events.rs`: append stays L6's one multi-row `INSERT … SELECT … FROM sessions s,
  unnest(…) WITH ORDINALITY`; `update_processed_at(ws, session,
  ids, at)` is one `UPDATE … SET doc = jsonb_set(doc, '{processed_at}', …) WHERE … AND event_id = ANY($ids) AND
  doc->>'processed_at' IS NULL RETURNING seq, doc`, so a step stamps exactly the events it read. The
  `pg_advisory_xact_lock(hashtext(session))` that L6 takes for a work token's results extends to every append of
  client events and answers, each taking it first in its transaction; a step's commit takes none, and neither does a
  create's insert of its initial events (S-10). Each event records
  its transaction id (`xid`, V27), and a reader serves events only below the oldest transaction still running
  (`pg_snapshot_xmin`, server-wide) and pages by (`xid`, `seq`), so a keyset read never skips an event that commits late.
  An event therefore waits until every older transaction holding a transaction id, on any database of the server, has
  ended: agentd holds none open across a model call, a tool or a stream (S-3), so the wait is its own short writes,
  and a long writing transaction from elsewhere delays every stream and every `events.list` read until it ends, seen
  as the largest `age(backend_xid)` in `pg_stat_activity` and the oldest entry in `pg_prepared_xacts`. No migration: `processed_at` stays in `doc`, as
  today. Tests: two stamps get disjoint events; a stamp leaves an unread event and a status event unstamped;
  concurrent appends to one session are read back in commit order, each once.
- **F2.** `sessions/src/service/events.rs` and a `signals` adapter over Valkey; per replica one log read per tick
  for every signalled session it streams. Tests: an event appended on one replica reaches another's stream in
  order; a dropped signal is recovered by the fallback timer; delete ends the other replica's stream.
- **F3.** `sessions/src/service/stream.rs`: the fallback timer of 5 s plus up to 1 s of jitter; the overload gate
  reads the pool's wait time and a 10 s cached `SELECT count(*) FROM pg_stat_activity` against `max_connections`;
  `store-postgres/src/pool.rs` opens the replica pool when `AGENTD_PG_READ_URL` is set and `events.list` uses it.
  Tests: with signals off and no long transaction open, an event reaches the stream within 6 s; with the gate forced, a new stream gets 529
  `overloaded_error` and an open one keeps streaming; with a replica URL set, `events.list` reads it and a step
  reads the primary.
- **E4.** Every event-log access stays behind its port (D18): `SessionEventReads` reads, and `SessionEventLog`,
  which extends it, appends, stamps and deletes. One method deletes events:
  `SessionEventLog::delete_events_of(&[(workspace, session)])`, 1 `DELETE FROM session_events USING unnest($ws, $ids)
  AS v(workspace_id, session_id) WHERE session_events.workspace_id = v.workspace_id AND session_events.session_id =
  v.session_id`; today's `delete_events` goes. Retention, `sessions/src/retention.rs` (new): every 5 minutes one
  replica wins `pg_try_advisory_lock(hashtext('event_retention'))` and holds that one pooled connection for the
  run, ending with `pg_advisory_unlock(hashtext('event_retention'))` on it; on any other exit, an error or a panic,
  the run detaches that connection from the pool and closes it, which frees the lock. A process's first run walks every archived
  session older than `$cutoff`, from the start of E4m's index; later runs walk `$cutoff - 1 hour` to `$cutoff`. Either walk pages
  by `(archived_at, session_id)`, 500 sessions a page: `SessionsStore::archived_between` issues 1 `SELECT
  workspace_id, session_id, doc->>'archived_at' FROM sessions WHERE (doc->>'archived_at', session_id) > ($after,
  $after_id) AND doc->>'archived_at' < $to ORDER BY doc->>'archived_at', session_id LIMIT 500`, then 1
  `delete_events_of` for that page, until a page comes back short. The read crosses from the sessions store to the
  event log's port, which sql-transactions rule 7a's single statement cannot do without tying the log to Postgres:
  the user's port rule (D18) wins. Each DELETE covers at most 500 sessions. `agentd.retention.last_success` is a
  metric, and `docs/operations.md` names its threshold (no run for 15 minutes while a period is set, inside the
  1-hour horizon). For an outage longer than the horizon, restarting one replica makes its first run walk from the
  oldest. Its test: the
  metric advances after a run. Session delete, in
  `sessions/src/service/lifecycle.rs` and `store-postgres/src/entities/sessions.rs`: `SessionsStore::delete` is one
  transaction: 1 `SELECT pg_advisory_xact_lock(hashtext($session))`, the lock every append takes (F1), so an append in flight finishes first and a later one finds no session; from PR 6, 2 `DELETE FROM loop_steps`, the
  session's own step, then its threads' steps, before the session row, in the lock order a step's commit takes, so a
  queued step is gone and a running one finds its claim gone at commit and rolls back (S-4); 1 `DELETE FROM sessions
  WHERE workspace_id = $1 AND session_id = $2 AND status <> 'running' RETURNING doc`, and on 0 rows 1 `SELECT status
  FROM sessions WHERE …` on the failure path to answer 404 or today's `cannot delete a running session` error, the
  steps' delete rolling back with it; from PR 4, W3's stop (W-11: 1 UPDATE); from PR 7, MC1's `mcp_connections` delete
  (MC-22: 1 `DELETE FROM mcp_connections WHERE workspace_id = $1 AND session_id = $2`). `SessionsStore::delete` calls
  those two methods with its transaction, so each has one version, taking the caller's connection. Today's pre-read of the session goes.
  After the commit, 1 `delete_events_of` with the one session (E-4), outside the transaction because the log sits
  behind its port; a crash between the two leaves events no API can reach (an accepted risk under SRE). Tests: with a
  period of 1 day, an archived session two days old loses its events and one archived today keeps them; turning the
  setting on purges sessions archived 30 days ago; a run that fails mid-page leaves the lock free for the next run; a run skipped for 40 minutes is caught by the next; two replicas
  never run retention at once; with no period set, nothing is deleted; a deleted session's events are gone; a
  `user.message` racing a delete has one of three outcomes, each asserted in a looped test: the session runs and the
  delete answers 409; the message is refused because the session is gone; or the message is accepted, then the
  delete succeeds and the work item reads stopped. S1's test in PR 6 adds that no step runs after the delete.

#### PR 6. The loop

- **L1 to L5.** `crates/engine` restored from `16805c8^` (each file under 200 lines): L1 model clients and router,
  the one retry layer (M-2), cache marks (M-3); L2 history, prompt, permission policies; L3 the turn, built-in
  calls parked as `agent.tool_use`; L4 threads, delegation, interrupts (L-6, L-7); L5 grading on its own thread,
  budget and usage through `record.rs`. No statements of their own; the step (S2) reads and writes. Tests: the old
  engine's unit tests over a fake contract, plus a parked call, an interrupt pair with live's text, and the budget
  cases.
- **S1.** `sessions/src/steps.rs` (port) and `store-postgres/src/entities/loop_steps.rs`. Statements in the next
  section. Tests (`store-postgres/tests/pg_steps.rs`): two workers race for one step and only one runs it; a worker
  killed after the model call and before its commit, the step reruns after its lease and its events are appended
  once; a lease that runs out is taken over and the late commit is rolled back; a wake during a step runs another
  step; deleting a session during a running step makes that step's commit roll back, and no step runs after the
  delete.
- **S2.** `crates/engine/src/worker/` (claim, run one step, commit; `memory.rs` for admission),
  `api/src/config/role.rs` (`AGENTD_ROLE`, `AGENTD_MODEL_CONCURRENCY_PER_WORKSPACE`, `AGENTD_MODEL_ATTEMPTS`,
  `AGENTD_MEMORY_TARGET`) and `api/src/config/store.rs` (`AGENTD_DB_POOL_SIZE`); the two gauges come from 1 `SELECT count(*) FILTER (WHERE lease_until IS NULL AND due_at <=
  now()), count(*) FILTER (WHERE lease_until > now()) FROM loop_steps` every 10 s per replica. Tests: an `api`
  replica claims no step; two `loop` replicas share the queue; a workspace at its limit leaves its next step for
  later and others run; a worker claims steps while its memory is under the target; the gauges match the table.
- **M1.** `engine/src/model/budget.rs` (new): per provider and minute, one Valkey `INCRBY` of requests and of the
  estimated input tokens (CP-1) on a key that expires after 120 s; over the budget, the step is deferred with the
  statement in the step queue table and no model call. Tests: with a budget of 2 requests a minute, a third step is
  deferred to the next minute and runs then; Valkey down fails the step's claim back to the queue, not open.
- **L7.** `sessions/src/service/work.rs`: a session launches nothing; its work item is queued at create, before
  the session row is written, on its environment's queue or the runtime queue, and the loop serves every session.
  Its event log is its whole state (D8). Tests: the live poll-path cases replayed with `ant` pollers and the scripted
  model.

#### PR 7: compaction, thinking and the grader

- **CP0.** `engine/src/model/windows.rs` (new) reads each model's window from its provider's list once per process: Anthropic's `GET
  /v1/models/{id}` `max_input_tokens`, OpenRouter's `GET /api/v1/models` `context_length` (D42). Tests: a scripted
  models endpoint per provider gives the window once; a model its provider does not list refuses to start a step
  with a clear log line.
- **CP1.** `engine/src/turn/compact/` (new, each file under 200 lines): `estimate.rs` (CP-1 from the last
  `span.model_request_end` usage and the bytes since), `prompt.rs` (CP-3). Prompt building only; no statement.
  Tests: a 50,000-token result reaches the prompt cut at the limit and the stored event is whole; no result is
  cleared from a later prompt (CP-2).
- **CP2.** `engine/src/worker/compact.rs` and `turn/compact/summary.rs`: the step chooses compaction when CP-4's threshold is
  passed and CP-5 holds; the summary call reuses the turn's system prompt and tools (so the prompt cache hits) with
  `compact-2026-09-04`; the checkpoint event's stored `checkpoint` object holds the block, `through_seq` and the
  model, and the API's typed event drops it on read. Statements: the step's commit (step queue table) appends the
  checkpoint in its multi-row INSERT; a thread's step reads its thread from its latest checkpoint and the events after it
  (S-3) and builds its prompt from them. Tests (a scripted model with a 20,000-token
  window, so 80% is reached in a few turns): a long scripted conversation compacts once, writes one `agent.thread_context_compacted` with live's
  fields only on list and stream, and the next call sends the block first and unmodified; a fact planted in an early
  user message is in the first prompt after compaction (verbatim or in the summary); a second compaction starts from
  the first checkpoint; a step with a tool call waiting does not compact; a summary call that returns no block
  leaves the whole, capped prompt, the next model call takes the turn, and compaction runs again before the model call after it; every call after compaction sends the
  `compact-2026-09-04` beta header with the block (CP-7). A recall check against a real model runs only with the
  user's OK (D22).
- **CP3.** `engine/src/turn/compact/summary.rs` (the handoff prompt) and `engine/src/worker/compact.rs` (the trim
  before the call and the model-change check). Tests: an OpenAI-scripted thread compacts with the handoff prompt and starts its next prompt with the
  summary; a compaction request over the window leaves out its oldest calls before the call; a checkpoint written by
  another model compacts again before the next turn.

- **TH1.** `engine/src/model/anthropic.rs` asks for thinking (L-21, D47): adaptive, or a budget on the models that
  take one; the worker keeps each reply's signed thinking beside its `agent.thinking`, and the history sends it back
  first in its message. No statement of its own. Tests: anthropic "thinking is adaptive except on the models that take
  a budget"; worker "a reply's signed thinking is kept beside its agent thinking"; history "a call's kept thinking goes
  back first in its message".
- **GR1.** `engine/src/worker/grade.rs`, `worker/reply.rs` and `worker/stall.rs`: the grader grades in its reply's
  text (L-22, D62), a reply with no grade gets a nudge, and a grader that keeps ending its turn without one fails its
  round; its thread compacts as any thread, the compaction block first and the grader's task after it (L-23, D60),
  and a compaction's call is not a turn the grader ended. Tests: `agent_loop` "an outcome is graded on its own thread
  until satisfied".

#### PR 7: keys from the environment

- **W1.** `api/src/config/work.rs` and `api/src/config/keys.rs` read agentd's keys from the environment (D59):
  `AGENTD_WORK_TOKEN_KEYS`, the placeholder ring (removed by D63) and `AGENTD_API_KEY_PEPPERS` as key rings parsed by
  `shared::hash::KeyRing`, `AGENTD_RUNTIME_KEYS` and the model keys. `shared::hash` signs with the ring's first key
  and names that key's id in each token. Boot: no statement and no Secrets Manager read; per request none. Tests: the
  `api` config tests (a ring is required and parsed, a malformed runtime key refuses to start, no key reaches
  `Debug`); `hash` "a token names its key and verifies while that key is in the ring"; `api-keys` "a key under an
  older pepper resolves and moves to the current one" (W-24, W-25).

#### PR 7: MCP and vaults

- **MC1.** `crates/engine/src/mcp/` (the MCP client over streamable HTTP) and
  `store-postgres/src/entities/mcp_connections.rs`. The step commit gains the MCP branch: the step queue port's
  commit (`sessions/src/steps.rs`) takes a `keep_due` flag, which `crates/engine/src/worker.rs` sets when the step
  leaves an allowed `agent.mcp_tool_use` unanswered or ran MCP calls with no model call (MC-25), and
  `store-postgres/src/entities/loop_steps.rs` then issues the
  release UPDATE with no DELETE (the step queue table's Commit row). Per step: 1 `SELECT * FROM mcp_connections WHERE workspace_id =
  $1 AND session_id = $2`; a reconnect (MC-15) sends `initialize` and `tools/list` and writes 1 `INSERT … ON CONFLICT
  (workspace_id, session_id, server_url) DO UPDATE`; a `notifications/tools/list_changed` adds `tools/list` and the
  same upsert; the session's delete commit adds 1 `DELETE FROM mcp_connections WHERE workspace_id = $1 AND session_id
  = $2`. Calls run with the step's deadline. An MCP tool call runs in the loop: no work item, no worker. The
  permission evaluation follows the agent's `mcp_toolset` configs; an `ask` idles the session as a built-in
  `always_ask` call does. Before connecting, the loop checks the environment's networking through
  `environments/src/egress.rs` (new, shared with MC3) and the resolved address. Tests against a scripted MCP server:
  tools listed and called, with `agent.mcp_tool_use` (`evaluated_permission` `allow`) and `agent.mcp_tool_result`;
  no work item is queued for an MCP call; a step commits `agent.mcp_tool_use`, leaves its `loop_steps` row due at once, and the next step calls the tool
  and commits its result with no model call, then the step after calls the model (MC-25); a server redirecting to
  `127.0.0.1` is refused (MC-11);
  a call whose server answers an error status, a 401 after connecting, or no answer within 125 s gets an `is_error`
  `agent.mcp_tool_result` with MC-26's content for that case and no `session.error`, and the turn goes on with the
  server still usable (MC-26, B27, B31); a 401 to an `initialize` or a `tools/call` that carried a credential is
  sent once more with no `Authorization` header before MC-4's error or MC-26's content is recorded (MC-28, B31); a
  static bearer refused at `initialize` records MC-4's message; a
  deferred MCP call (MC-20) makes exactly one model call in all; a second step sends no `initialize` and reuses the stored session id; a second
  turn keeps an open connection and sends no `initialize` (MC-15, B27); a 404
  to it or a changed credential `updated_at` reconnects; a `list_changed`
  notification refreshes the stored list; one session never reads another's row; deleting a session deletes its rows in that commit; an `always_ask` tool idles
  `requires_action`, runs after an allow and records an `is_error` result after a deny; a `limited` environment
  without `allow_mcp_servers` and with the host not listed records `mcp_connection_failed_error` without connecting;
  a URL resolving to `127.0.0.1` or `169.254.169.254` is refused; an unreachable server records
  `mcp_connection_failed_error`, the session continues, the same turn does not retry, and the next turn's start
  does.
- **MC2.** `crates/engine/src/mcp/credentials.rs`; `vaults/src/refresh.rs` (new), the loop's entry into the vaults
  service: `VaultService::refresh_mcp_oauth(&WorkspaceId, &VaultId, &CredentialId)`, which takes the session's
  workspace from the step, not an API `AuthContext`; `VaultCredentialStore::replace_credential(ws, vault, cred, guard, secret)` takes
  a `CredentialGuard` (`None`; `UpdatedAt(value)`, the row's `updated_at` equals it; `Unarchived`, the row's
  `archived_at` is null) and a `SecretWrite` (`Keep`, `Replace` or `Purge`), and answers `Matched`, `Changed`, `Archived` or `Missing`; with
  `Replace`, a write that matches no row is settled inside the method, in one place: 1 SELECT of the credential by key
  on the failure path; archived or gone, the method takes out the secret it wrote and answers `Archived` or
  `Missing`; changed by another writer, it moves the row's `updated_at` to a new time taken at that write (1 `UPDATE
  credentials SET doc = jsonb_set(doc, '{updated_at}', $bumped) WHERE … AND doc->>'archived_at' IS NULL`), so that an
  archive or delete waiting on its lock sees the change and starts again, and answers `Changed`; when that UPDATE
  matches no row the credential was archived or deleted meanwhile, so it takes the secret out and 1 more SELECT on
  the failure path answers `Archived` or `Missing`. With `Keep`, a miss runs no failure read and answers `Changed`,
  so the caller's own read is the only one. The main UPDATE writes the caller's `cred`, whose `updated_at`
  the caller sets to a new time taken for that write, never the guard's value (the refresh takes one for its claim
  and another for its final write); the method takes `$bumped` itself;
  `Replace` writes the secret before the row, so a crash between them leaves a fresher token under an old expiry and
  costs one more refresh; `Purge` deletes the secret after the row, as archiving does today; the API's update passes
  `Unarchived` and `Replace`, and archiving `None` and `Purge`; a refresh passes `UpdatedAt`. The API's update, in
  order: `get_credential` (1 SELECT by key, 1 `GetSecretValue`), as today; then `replace_credential` (1
  `PutSecretValue`, 1 `UPDATE credentials … AND doc->>'archived_at' IS NULL`), whose `Missing` is today's 404
  "credential not found" and `Archived` today's 409 "cannot update an archived credential". One method, in `entities/vault_credentials.rs`. Statements
  per step: 1 `SELECT * FROM credentials WHERE workspace_id = $1 AND
  vault_id = ANY($vault_ids) AND doc->'auth'->>'mcp_server_url' = ANY($urls) AND doc->>'archived_at' IS NULL` for all
  the agent's servers (an archived vault's credentials are archived with it, VA-3); then, for each server the step connects to or
  calls, 1 `GetSecretValue` through `SecretStore`. A refresh, in order, when the service sees the row's `updated_at`
  is more than 30 s old (when it is newer, another worker holds the refresh: the step ends and runs again 1 s later, MC-20):
  the claim, `replace_credential` with `UpdatedAt($read)` and `Keep` (1 `UPDATE credentials SET
  display_name = $2, has_secret = $3, doc = $4 WHERE workspace_id = $5 AND vault_id = $6 AND credential_id = $7 AND
  doc->>'updated_at' = $read`, the new `doc` carrying `updated_at = $now`); then the POST to `token_endpoint` (10 s
  timeout); then `replace_credential` with `UpdatedAt($now)` and `Replace` (1 `PutSecretValue`, then the same UPDATE
  recording the new `expires_at`, with a new `updated_at` taken at that write, so a vault archive that pre-read the
  claim's time sees the change and starts again). When that last write matches no row, `replace_credential` settles it as above: `Archived` or `Missing` means the
  credential was archived or deleted during the token call (by its own archive or its vault's) and its secret is
  already taken out; `Changed` means an API update came between the claim and the write, the refresh's token is in
  Secrets Manager under the API's row, the loop logs `refresh_overwrote_update` with the credential id, and the
  user's next update applies (an accepted risk under SRE, D41). A claim that matches no row (MC-23) re-reads with
  `get_credential` (1 SELECT by primary key, 1 `GetSecretValue`) and uses the token when unexpired; otherwise the
  step ends with its row due again in 1 s. A failed refresh records `mcp_authentication_failed_error`; H1
  adds the `vault_credential.refresh_failed` delivery. Tests: an expired token is refreshed, stored, its new expiry
  shown by `credentials.retrieve`, and used on the next call; two workers refreshing at once make one request to the
  token endpoint and the loser uses the stored token; a loser that finds the stored token still expired ends its step,
  which runs again 1 s later; a worker that reads an expired row claimed less than 30 s ago ends its step with no further read and runs 1 s later; an API update
  between a claim and its write logs `refresh_overwrote_update` and keeps the API's row; a worker killed after its claim lets another refresh after
  30 s; a refresh refused by the token endpoint records `mcp_authentication_failed_error`; a `token_endpoint` resolving to
  `127.0.0.1`, or redirecting to `169.254.169.254`, is not called and the refresh fails (MC-27); the credential comes from
  the first of the session's vaults that holds one, and none after that vault is archived; with none, the
  connection is unauthenticated and a refusing server records `mcp_authentication_failed_error`; a step that neither
  connects nor calls reads no secret; a rotated secret is used on the next call and an archived credential is not;
  no secret appears in any event, log line or output (a test sink scans them all).
- **MC3.** `sessions/src/service/lifecycle.rs` (162 lines): a create with `deployment_id` set checks the agent's MCP
  hosts against the environment's networking with `environments/src/egress.rs`, on the agent and environment rows
  create already reads, and refuses with a typed `mcp_egress_blocked` error; `run_error.rs` maps it to
  `RunErrorKind::McpEgressBlocked` (`mcp_egress_blocked_error`) and `apply_run_error` sets
  `PausedReason::Error { error }`. No new statement: the run row and the deployment row are written as for any
  failed fire. Tests: a deployment whose agent's MCP host is not allowed records a run with
  `mcp_egress_blocked_error`, creates no session, and reads back paused with live's `paused_reason`; with
  `allow_mcp_servers` true or the host listed, the fire creates the session; a session created directly (no
  deployment) is not checked at create.
- **VA1.** `sessions/src/service/lifecycle.rs`: an update with `vault_ids` keeps today's refusal with live's message;
  a create reads its vaults (1 `SELECT * FROM vaults WHERE workspace_id = $1 AND vault_id = ANY($ids)`) and refuses
  an archived or missing one. `vaults/src/rotation.rs` (new) takes the update rules out of `credentials.rs` and adds
  the fixed `token_endpoint` and the kept expiry, so `credentials.rs` stays under 200 lines. `vaults/src/validate.rs`
  (new) and a `mcp_oauth_validate` route in `routes.rs` (136 lines): 1 SELECT of the credential, 1 `GetSecretValue`,
  and `initialize` through an `McpProbe` port that the engine's MCP client implements, wired in `api`. Live's
  statuses and messages for VA-1, VA-2 and VA-4 are captured with a probe that makes no model call, and the tests
  assert them. The vault archive, the vault delete and the secret purge are `pub(super)` inherent methods of
  `PgVaultsStore` in `entities/vaults/archive.rs` (new, beside `vaults/secret.rs`, which holds `put_secret` the same
  way); the `VaultStore` methods in `entities/vaults.rs` call them, so that file, 140 lines after PR 2, shrinks by the
  delete's body. `purge_secrets(ws, vault, ids)` is shared by both. A vault's archive, in order: 1 `SELECT
  credential_id, doc->>'updated_at' FROM credentials WHERE workspace_id = $1 AND vault_id = $2 AND
  doc->>'archived_at' IS NULL`; `purge_secrets` for those ids; then one transaction: 1 `SELECT doc FROM vaults WHERE workspace_id = $1 AND
  vault_id = $2 FOR UPDATE` (VA-8), whose row decides the answer (none: 404; archived: today's answer, the vault as
  it is); 1 `SELECT credential_id, doc->>'updated_at' FROM credentials WHERE workspace_id = $1 AND vault_id = $2 AND
  doc->>'archived_at' IS NULL ORDER BY credential_id FOR NO KEY UPDATE`, compared with the pre-read; 1 `UPDATE vaults SET doc =
  jsonb_set(jsonb_set(doc, '{archived_at}', $now), '{updated_at}', $now) WHERE workspace_id = $1 AND vault_id = $2`; 1 `UPDATE credentials SET has_secret = false, doc = jsonb_set(jsonb_set(doc,
  '{archived_at}', $now), '{updated_at}', $now) WHERE workspace_id = $1 AND vault_id = $2 AND doc->>'archived_at' IS
  NULL`; and H1's 1 multi-row `INSERT INTO webhook_deliveries` built from the locked SELECT's ids
  (H-6). When the locked credentials SELECT shows an id the pre-read missed (a credential whose create committed
  before the lock), or an `updated_at` that differs from the pre-read's (an update or a refresh that committed between the purge and
  the lock, and may have written a secret), the transaction rolls back and the archive starts again from the
  pre-read. Each restart is caused by a write that committed in that window, one per write; the loop ends once no
  create, update or refresh lands between a purge and its lock, and has no new answer. So no archived credential
  keeps its secret. The service's `get_vault` read stays. A vault's delete, in order: 1 `SELECT credential_id, doc->>'updated_at' FROM credentials WHERE
  workspace_id = $1 AND vault_id = $2` (archived ones included); `purge_secrets` for those ids; then one transaction: 1 `SELECT doc
  FROM vaults WHERE workspace_id = $1 AND vault_id = $2 FOR UPDATE` (none: 404; its doc is the answer), 1 `DELETE
  FROM credentials WHERE workspace_id = $1 AND vault_id = $2 RETURNING credential_id, doc->>'updated_at'` (a DELETE
  returns the deleted rows' values) and 1 `DELETE FROM vaults WHERE workspace_id = $1 AND vault_id = $2`, rolled back
  and started again when a returned id was not purged or its `updated_at` differs from the pre-read's, once for each
  write that landed in that window. Credential create (VA-7): the service's reads and checks stay as today and in today's order, so
  every answer keeps its precedence: `get_vault` and its 404 and archived 409; `display_name`, `auth` and
  `validate_auth`; `list_credentials`, which issues the store's `require_vault` SELECT and 1 SELECT of the vault's
  credentials, for the count limit and the duplicate check; then `metadata`; then the secret write; then one transaction in
  `entities/vault_credentials.rs`: 1 `SELECT doc FROM vaults WHERE workspace_id = $1 AND vault_id = $2 FOR SHARE`,
  which waits for an archive or delete in progress and refuses a vault archived or deleted since the service's read
  with today's 409 "cannot add credentials to an archived vault" or 404, then 1 `INSERT INTO credentials`; this
  locked read closes the race and decides nothing the service's read has not already answered; the secret is taken
  back out when the transaction rolls back, as today. A credential's own archive adds H1's delivery INSERT
  to its commit. Tests: each of VA-1 to VA-5, VA-3 with a running session that keeps running and gets no credential
  from the archived vault at its next step; a secret delete that fails leaves the vault unarchived, and the retried
  archive finishes; a credential create racing an archive or a delete, in a looped test, is either refused or
  archived (or deleted) with its secret purged, and never left unarchived in an archived vault (VA-7, VA-8); an
  archive and a delete that each find a credential created after their pre-read start again and finish with it
  purged; an archive or a delete whose credential is updated between its purge and its lock starts again and finishes with
  no secret left; an update of a credential archived after the update's read answers 409 and leaves no secret, and
  of one deleted after it answers 404; a refresh whose token call spans a vault archive, and one that spans the
  credential's own archive, each end with no secret; an API update during a refresh's token call, then a vault
  archive whose purge comes before the refresh's secret write, ends with no secret; a refresh whose final write
  matches after an archive's pre-read makes that archive start again; a vault archive that commits between a
  refresh's failure-path SELECT and its bump leaves the bump matching no row, and the refresh takes its secret out
  and answers `Archived`; `mcp_oauth_validate` answers `valid` against a scripted server that accepts the token, `invalid` on 401, `unknown` when unreachable.

#### PR 7: schedules, the change feed and webhooks

- **K1.** The outbox, `store-postgres/src/entities/schedules/outbox.rs`: in the deployment write's transaction, 1
  `INSERT INTO schedule_outbox (target, change) … RETURNING seq` and 1 `DELETE FROM schedule_outbox WHERE seq = $1`
  (K-1). Its handler, `ScheduleOutbox`, applies each change the feed hands it to the scheduler sink. The built-in
  sink, `entities/schedules.rs`: an upsert is 1 `INSERT INTO schedules … ON CONFLICT (target) DO UPDATE`, a pause or
  unpause 1 `UPDATE schedules SET paused = $2 WHERE target = $1`, a removal 1 `DELETE FROM schedules WHERE target =
  $1`. The tick, `schedules/tick.rs`, per replica every 10 s, one transaction: 1 `SELECT target, spec, next_fire_at,
  now() FROM schedules WHERE next_fire_at <= now() AND NOT paused ORDER BY next_fire_at LIMIT 100 FOR UPDATE SKIP
  LOCKED`; 1 `UPDATE schedules SET next_fire_at = v.next FROM unnest($targets, $nexts) AS v(target, next) WHERE
  schedules.target = v.target`; 1 `DELETE FROM schedules WHERE target = ANY($done)` for a schedule with no next time;
  then the on-time fires, after the commit (K-2, K-9, K-6). The fire inbox, `entities/fire_claims.rs`, per fire: 1 `INSERT
  INTO fire_claims … ON CONFLICT (workspace_id, target, scheduled_at) DO UPDATE SET claimed_at = now(), attempts =
  attempts + 1 WHERE NOT done AND attempts < 3 AND claimed_at < now() - 15 min`; when it wins no row, 1 SELECT of the
  row on that path; after the run, 1 `UPDATE fire_claims SET done = true` (K-7, K-8). The change feed:
  `changes-kafka` (rdkafka, CH-2) and `signals-valkey/src/changes.rs` with its trim (CH-3), and
  `signals-valkey/src/fires.rs` for the fires an external scheduler delivers. Tests: `pg_schedules` "a due
  schedule fires once across two schedulers and moves to its next time", "a fire more than a minute late is skipped
  and a paused one waits", "the outbox's changes reach the sink in order…", "an outbox change that never decodes is
  passed over"; `pg_fires` "one of many concurrent claims runs the fire and the rest wait", "a claim whose owner
  stopped is taken over until its attempts run out"; `change_feed` "a deployment write leaves the outbox empty", "a
  deployment's schedule changes reach the scheduler through the WAL".
- **H1.** `crates/resources/webhooks`: endpoints and their sealed secrets in Postgres, read by each replica on first use and
  held 5 minutes, at most 10,000, and let go when a change commits (H-7, D49); one INSERT of deliveries per status change, one row per enabled endpoint of
  the organization, a session's archive among them (F-6), in its commit; the change feed hands each new `webhook_deliveries` row to the sender, which signs,
  POSTs with a 10 s timeout, runs the row's two retries on a task of its own, and marks the row with 1 `UPDATE
  webhook_deliveries SET delivered_at` or `dropped_at`, `attempt` (H-4). Tests: signature verified with the SDK's
  `client.beta.webhooks.unwrap()`; a 401 receiver sees three attempts with one `webhook-id`; a pending delivery is
  sent by a sender started after it was written; a failed OAuth refresh sends `vault_credential.refresh_failed`; archiving a vault with two
  credentials sends one `vault.archived` and two `vault_credential.archived` deliveries, each with live's data; each
  other lifecycle event sends one (H-6). The other vault and credential writes take their delivery INSERT into one
  transaction with the write. One function writes every delivery row: `insert_deliveries(conn, rows)` in
  `store-postgres/src/entities/webhook_deliveries.rs`, which the step commit, `entities/vaults.rs`,
  `entities/vaults/archive.rs` (the vault archive and delete) and
  `entities/vault_credentials.rs` call inside their own transactions. The webhooks crate owns the port, builds each body and resolves the
  configured endpoints (D20), and passes built rows in: `VaultStore` and `VaultCredentialStore` methods that write
  gain a `deliveries: Vec<DeliveryRow>` argument. vault
  create, 1 `INSERT INTO vaults` and 1 delivery INSERT; credential create, VA1's statements with 1 delivery INSERT added to its
  transaction; credential delete, 1 SELECT of the row as today, whose doc is the answer, then the secret delete
  first, as the vault's archive and delete purge first and as `delete_credential` already tolerates a missing
  secret, then 1 `DELETE FROM credentials WHERE …` and 1 delivery INSERT; vault delete, VA1's statements with 1
  multi-row delivery INSERT added to its transaction: `vault.deleted` and one `vault_credential.deleted` per
  credential, archived ones included, as live sends them (B30). Tests: each write's delivery lands in its commit and none lands when the write
  fails.

#### PR 7: removals

The removals are in PR 7 (D44).

- **RM1.** Removes `harness/`, `api/src/harness.rs`, `HarnessContract` writes used only by the harness, the harness
  CI job. CI's `sdk` job runs agentd's loop with the scripted model, and built-in tools on the official worker
  (`ant beta:worker poll`) on the runner against a `self_hosted` environment (D46).
- **RM2, RM3.** Remove the crates and wiring named in the removal sites table (Audit); they belong to the container
  project (Out of scope).

#### PR 7: conformance, metrics and docs

- **J1.** `conformance/java` (Gradle, `com.anthropic:anthropic-java` 2.52.0 from the version catalog): the TypeScript
  suite's cases the Java SDK can express (J-1), against agentd with only the base URL changed, run in the `sdk` CI job
  after the TypeScript suite. Tests: the suite itself (`./gradlew test`), green in CI.
- **SRE.** The loop exports `agentd.loop.*` metrics over OTLP beside the API's, and the SLO table names each SLI's
  metric; `docs/operations.md` names each signal with its threshold and action, backend-neutral, and agentd holds no
  production alert rule or alarm (D54). `perf/` (k6) is the load test, run by hand, and the `perf-smoke` workflow runs
  it on demand (D55). The docs describe the roles, the settings and a deployment. Tests: the metrics' unit tests; the
  load test's numbers go on the PR.

### The step queue: statements per operation (S1, S2)

| Operation | Statements |
|---|---|
| Create with `initial_events`, one transaction (S-10) | 1 `INSERT INTO sessions` with status `running`; 1 `INSERT INTO session_events … SELECT FROM sessions … unnest` of the initial events; the Enqueue statement for the session's own step. It takes no advisory lock: no other writer sees the row before this commit. A create with no events inserts only the row, status `idle` |
| Enqueue, in the commit that appends the waking event | 1 `INSERT INTO loop_steps (workspace_id, session_id, thread_id) SELECT … FROM sessions CROSS JOIN unnest($threads) … ORDER BY thread_id ON CONFLICT (workspace_id, session_id, thread_id) DO UPDATE SET wakes = loop_steps.wakes + 1, due_at = least(loop_steps.due_at, now())`, for the session's own step (`thread_id` `''`) or the threads a step wakes; a session that is gone gets no step |
| Claim, one transaction | 1 `SELECT … WHERE due_at <= now() AND (lease_until IS NULL OR lease_until < now()) ORDER BY due_at FOR UPDATE SKIP LOCKED LIMIT 1`; 1 `SELECT pg_try_advisory_xact_lock(hashtext($workspace))`, and when it returns false the claim ends, so no claimer waits on the lock while holding a row; 1 `SELECT count(*) FROM loop_steps WHERE workspace_id = $1 AND lease_until > now()`; at the limit, 1 `WITH free AS (SELECT … WHERE workspace_id = $1 AND (lease_until IS NULL OR lease_until < now()) FOR UPDATE SKIP LOCKED) UPDATE loop_steps SET due_at = greatest(due_at, now() + interval '1 second') FROM free …` defers the workspace's free steps, skipping rows another transaction holds, and the claim ends; under it, 1 `UPDATE … SET lease_owner = $me, lease_until = now() + $lease seconds, attempts = attempts + 1` |
| Thread step read, no transaction open | 1 `SELECT doc FROM sessions`; 1 `WITH cuts AS (…) SELECT … FROM session_events` of the thread from its latest checkpoint, the session-wide events and the answers to its calls by `LEFT JOIN` (S-3), run once more whole for a grader that compacted; the rubric file reads; 1 `SELECT sum(…) FILTER (…) FROM session_events` (usage); 1 `SELECT DISTINCT ON … FROM unnest(…) JOIN skill_versions` (the agent's skills); 1 `SELECT doc FROM session_events` of the session's queued client events (`unprocessed_events`) when the call starts, on each session signal during it, and after the reply; the model call |
| Thread step opening write, one transaction | 1 `UPDATE loop_steps SET lease_until` (held); 1 `stamp` UPDATE of the client events it read; 1 `INSERT … SELECT` of the call's start; when it sets the status, 1 `SELECT doc FROM sessions … FOR NO KEY UPDATE`; when the status changed, 1 `UPDATE sessions`; when the status changed or the write writes `session.status_running`, 1 `SELECT org_id FROM work_items` and the status webhooks' inserts (H1, H-1) |
| Thread step commit, one transaction | the Enqueue statement, waking the session's own step; 1 `DELETE FROM loop_steps WHERE … AND lease_owner = $me AND attempts = $claimed AND wakes = $claimed_wakes`, and when it deletes nothing (woken, or an allowed `agent.mcp_tool_use` left for the next step, MC-24), 1 `UPDATE … SET lease_owner = NULL, lease_until = NULL, due_at = now() WHERE … AND lease_owner = $me AND attempts = $claimed`; when that UPDATE updates nothing, the claim was taken over: roll back; 1 `stamp` UPDATE; 1 `INSERT … SELECT` of the step's events; with a verdict only, 1 `SELECT … FOR NO KEY UPDATE` and 1 `UPDATE sessions` |
| Session step, no transaction open | 1 `SELECT doc FROM sessions`; the thread step read for every thread, processed tool results without their content; the rubric file reads; the usage sum; on a second interrupt, the work item's halt; no model call |
| Session step commit, one transaction | the DELETE or release of its own row, as a thread step's; 1 Enqueue statement waking every thread it gives a step; 1 `stamp` UPDATE; 1 `INSERT … SELECT` of its events; 1 `SELECT … FOR NO KEY UPDATE`; when the status or usage changed, 1 `UPDATE sessions`; when the status changed or the commit writes `session.status_running`, 1 `SELECT org_id FROM work_items` and the status webhooks' inserts (H1, H-1) |
| Lock order | a session's create takes no lock, since no other writer sees its row before its commit; a client append, an answer, the archive, the delete and every step take their locks in one order: the session's advisory lock (`pg_advisory_xact_lock(hashtext($session))`, which no step takes), then the session's own step row, then the threads' step rows (by `thread_id`), then the session row; so no step waits on the advisory lock while holding a row, and no session write deadlocks with another. The archive (`PgSessionsStore::replace` when `archived_at` goes from unset to set) takes the advisory lock before its `SELECT … FOR UPDATE` of the session row, whether or not it terminates the session; a replace that does not archive takes no advisory lock |
| Defer at the account-wide model budget (M-4), a credential claimed by another worker (MC-20), or a lost refresh claim whose stored token is still expired (MC-23) | 1 `UPDATE loop_steps SET lease_owner = NULL, lease_until = NULL, due_at = $when WHERE … AND lease_owner = $me AND attempts = $claimed` |
| Compaction step (CP2) | the thread step's read, opening write and commit; the commit's INSERT carries the checkpoint |
| Takeover | the Claim statements: a lease that has run out is claimable |

## Rollout

- agentd is not deployed: it has no stage and no prod (D45). A PR merges on green CI and a local replay with
  `driver.py` against agentd built from its branch (role `all`, the official worker polling); the load test runs by
  hand once for a PR that changes the loop, with its numbers on the PR (D55).
- Every session runs on the loop from its create; no session depends on a harness (D44).
- Per deployment environment, the settings (`AGENTD_ROLE`, model limits, the keys, the change feed's brokers) live
  in its configuration; its webhook endpoints are made with `agentd webhook-endpoints` as a job.
- `agentd-worker`'s Cloudflare launcher serves a runtime queue only after Cloudflare has raised the account's vCPU
  capacity (G1) above the expected peak.

## Out of scope

- The DynamoDB event log (D18), the scale-up step for large workspaces, planned when appends pass 2,500/s or Postgres CPU passes 70% for 1 hour (SRE, scale-up triggers).
  The event log stays behind its port; the switch replaces the adapter behind it and the two Postgres guarantees named
  below. Its requirement for that plan: where a
  workspace is listed for DynamoDB, the API shall keep its new sessions' events in DynamoDB behind the same port,
  with the same order, take and read semantics, and keep each session in the store it was created in. That plan
  also solves what one Postgres commit gives today: a step's claim release, stamps and appended events together
  (S-3); and it moves retention (E-2) to DynamoDB's own expiry, set when a session is archived.
- Envelope encryption (D30): the scale-up path for credential storage, behind `SecretStore` in agentd and the swap's
  credential source in `agentd-worker`, for MCP and `environment_variable` credentials together. It is planned when
  its trigger fires (SRE, scale-up triggers).
- Tunnels and user profiles (D37, B25): each gets its own parity plan.
- **`agentd-worker`**, the container project (its own repository, D6), built to section 11: the image running the
  official `EnvironmentWorker` unchanged; the Docker launcher for development and CI, the Cloudflare launcher for our
  `cloud`, and the optional Fargate (with its fleet) and EC2 launchers; staging files in and outputs out through the
  public files endpoints with the work token (FO-1, FO-2); `/workspace` snapshots; the swap (the Cloudflare Durable
  Object's handler, or the optional AWS egress proxy) with networking enforced by default and secret injection on in
  our `cloud` deployment and off by default elsewhere (D25); our runtime poller and its `--on-work` command. It
  speaks only the public API, so it runs against live as well. Its plan is a separate document. agentd holds no
  `sandbox-docker`, `sandbox-worker` (with its relay binary) or egress crate; they belong to the container project
  (RM2, RM3).
- Session webhook registration through an API: live has none (B8).
- The Java suite's cases the Java SDK 2.52.0 cannot express (J-1): it has no Admin API service, so its workspace and
  organization cases check only the admin key's refusal, and the memory version, upload and stream cases run only in
  the Python and TypeScript suites.

## Deployment

The launch deployment (D34) and the scale-up path, each switch a setting:

| Part | Launch | Scale-up, and its switch |
|---|---|---|
| agentd | one container, `AGENTD_ROLE=all`, on tosspaper's existing host or ECS, behind its load balancer and NAT | separate `api` and `loop` services (`AGENTD_ROLE`), loop workers autoscaled on `agentd.loop.steps_due` |
| Postgres | its own `agentd` schema in tosspaper's Postgres, a pool of 10 per replica (`AGENTD_DB_POOL_SIZE`) | its own RDS instance (`AGENTD_PG_URL`), then RDS Proxy in front (the same setting), then a read replica (`AGENTD_PG_READ_URL`) |
| Pub/sub | tosspaper's Valkey | its own Valkey (`AGENTD_VALKEY_URL`), or a Valkey cluster (`AGENTD_VALKEY_CLUSTER=true`) |
| Change feed | Debezium Server, one instance, reading Postgres's WAL (`wal_level=logical`) into self-hosted Kafka (`AGENTD_KAFKA_BROKERS`), so Valkey needs no durability (D52) | unchanged; with `AGENTD_KAFKA_BROKERS` unset the feed is Valkey Streams |
| agentd's keys | environment variables, filled however the deployment chooses (D59) | unchanged |
| Objects, logs, metrics | tosspaper's S3 bucket, logs and metrics | unchanged |
| Event log | Postgres, behind the event-log port | DynamoDB for large workspaces behind the same port, a later plan (Out of scope) |
| Credentials | the secret store: Postgres sealed under master keys, Secrets Manager or SSM Parameter Store (secret-store ADR 0001) | Secrets Manager or SSM Parameter Store for our `cloud` egress |
| `cloud` sandboxes | Cloudflare Containers, no warm pool; our runtime poller on tosspaper's host | the same, with a raised account capacity; Fargate with its fleet and `warm_buffer` for an AWS-only operator |

Cost at launch for 10,000 extractions a month, excluding the model (G2): agentd, Postgres, Valkey and S3 run on
what tosspaper already pays for. Cloudflare: the $5 Workers plan; containers from about $23 (`basic`, 5 minutes of
full CPU per extraction) to about $93 (`standard-1`, 10 minutes at half CPU), after the plan's included usage;
Durable Objects under $5. AWS data transfer for staging documents from S3 to Cloudflare, about $15 to $20 for some
200 GB. Secrets Manager, $0.40 a credential a month. In all about $45 to $125 a month.

## SRE

### SLOs

The targets for the API, step start, event delivery and turns are in
[observability's Targets](../observability-slos/decisions.md#targets). Production alarms belong to the infrastructure
(D54). One target has no metric of agentd's yet:

| Component | SLI | Metric | SLO |
|---|---|---|---|
| Tool-call dispatch | `agent.tool_use` on the worker's stream within the threshold / all built-in calls | none yet | 90% < 250 ms, 99% < 1 s |

### Sizing at the peak

| Resource | Calculation | Result |
|---|---|---|
| Steps | 10^4 sessions / 20 s per step (N1, N2) | 500 steps/s |
| Event appends | 500 steps/s × about 10 events per step (N3) | 5×10^3 events/s, one multi-row INSERT per step |
| Step statements | about 10 per step, plus 1 when the step changes the session's status (a webhook delivery INSERT) | about 5×10^3/s on Postgres |
| A workspace at its limit | 4 statements per claim that finds it at the limit; a step enqueued during the deferral can cause one more | bounded by the enqueue rate of workspaces at their limit plus one deferral per second each |
| Log reads | 500 steps/s × a thread's events since its latest checkpoint plus the session-wide events (S-3) | a thread's own events are bounded by its compaction; the session-wide events and a compacted grader's whole round are not; measured in the load test; `events.list` moves to the read replica when it grows |
| Model calls | 500/s at most, 32 at once per workspace (D13), and the account-wide budget (M-4) | bounded by M-1 and M-4 |
| Compaction calls | one per thread each time it reaches the summary threshold; a step that compacts makes no turn call | at most the model call rate, measured in the load test |
| MCP per step | an MCP tool call adds two steps, the tool step and the model step after it (MC-24, MC-25), and one locking `SELECT` and one `UPDATE` that mark it sent (agent-gaps AG-20); 1 `mcp_connections` SELECT and 1 credential SELECT per step; `initialize` and `tools/list` only on a reconnect (MC-15); 1 `GetSecretValue` per server the step connects to or calls (MC-6) | at most 500 secret reads/s when every step calls one server, about 1.3×10^9 a month, about $6.5k a month at $0.05 per 10,000 calls (Q1); a step that calls no MCP tool reads none |
| Swap reads (Cloudflare) | each credential read at most once per 5 minutes per session object (CF-6) | 10^4 sessions × c credentials / 300 s = 33c reads/s |
| Secrets Manager in all | MCP plus swap reads against the fixed 10,000/s regional `GetSecretValue` limit (Q1) | under 600/s with one credential each; the envelope trigger fires at 5,000/s |
| Loop workers | steps in flight = 500/s × model latency; each worker claims steps while its memory is under `AGENTD_MEMORY_TARGET` (S-8) | about 15,000 steps in flight at a 30 s latency; the worker count follows each step's memory, measured in the load test; replicas scale on memory and `agentd.loop.steps_due` |
| Database connections | loop workers and API replicas × a pool of 10 (`AGENTD_DB_POOL_SIZE`) | about 1,000 at an assumed 100 replicas, the count the load test measures: past a single instance's comfortable `max_connections`, so RDS Proxy is on before this peak (trigger below) |
| `cloud` sandboxes on Cloudflare | 10^4 sessions × 1/4 to 1/2 vCPU against the 1,500 vCPU default (G1) | 2,500 to 5,000 vCPU: a capacity raise is agreed with Cloudflare before production volume |
| Fargate fleet (AWS-only operators) | one task per active session | the Fargate vCPU and ENI quotas (Q4) are raised with AWS before production volume |

### Scale-up triggers

Each trigger is a signal and a threshold for the deployment's monitoring backend to open a ticket on, not a page
(D54); the scale-up is a setting change (Deployment).

| Trigger | Metric | Threshold | Action |
|---|---|---|---|
| Postgres connections | `AWS/RDS` `DatabaseConnections` over `max_connections` | above 70% for 15 minutes; also checked at deploy time as loop workers × pool size | add RDS Proxy (transaction pooling) |
| Secrets Manager reads | `AWS/Usage` `CallCount` for Secrets Manager `GetSecretValue` | above 5,000/s (50% of the limit) for 15 minutes | plan envelope encryption (D30) |
| Log reads | `events.list` p99 latency | above 500 ms for 1 hour | configure the read replica |
| Event-log load | events appended per second, and `AWS/RDS` `WriteIOPS` and `CPUUtilization` | appends above 2,500/s (half the sizing peak) or Postgres CPU above 70% for 1 hour | plan the DynamoDB event log (Out of scope) |
| Sandbox start | time from work item queued to first `user.tool_result` | p99 above 10 s for 1 hour | a warm buffer on Fargate, or a capacity raise on Cloudflare |

### Operational signals

`docs/operations.md` names a threshold and an action for each signal it lists. Among them: when
`agentd.retention.last_success` shows no run for 15 minutes while a retention period is set, read retention's `warn`
lines; when the change feed's slot lag, Debezium's
health or the feed's backlog passes its threshold, schedules and webhooks wait until the feed moves again (CH-1).
For a retention outage longer than its 1-hour horizon, restarting one replica makes its first run walk every archived
session (E4).

### Accepted risks

| Risk | Bound | Reopens when |
|---|---|---|
| A revoked `environment_variable` credential keeps working in a running `cloud` session for up to 5 minutes (CF-6) | 5 minutes, per session object | live documents a shorter re-resolution, or a customer needs immediate revocation |
| The Cloudflare launcher's AWS read key is a static key (G8) | `GetSecretValue` on tagged secrets only, from Cloudflare's IP ranges, rotated every 90 days | Cloudflare documents a Worker identity AWS accepts |
| An API update of an `mcp_oauth` credential made during a refresh's token call (at most 10 s) and the refresh's secret write can overwrite each other (MC2) (D41) | 10 s per refresh, logged as `refresh_overwrote_update`; when the API's update carried a token from a new authorization, that token is lost, the next refresh on the old grant may fail with `vault_credential.refresh_failed`, and the user updates the credential again | a customer reports a lost update, or the log shows it more than rarely |
| A credential update that loses every claim answers `409` with its secret already written, since the secret is stored before the row's claimed write (D41) | at most 3 reads per update; the stored secret is the update's own, under the row another writer left | a customer reports a `409` update whose new token is in use |
| `mcp_oauth_validate` refreshes without the 30 s hold (MC-7), so a validate that reads the row right after a loop refresh claimed it can send a second token request with the same refresh token | one validate call; the losing refresh records `vault_credential.refresh_failed`. The hold would answer every validate made within 30 s of a create or update `unknown` | a token endpoint that revokes on refresh-token reuse, or a customer report |
| A webhook delivery's retries run on a task in memory, so a restart between attempts leaves the row pending with neither `delivered_at` nor `dropped_at` (H-4) | the deliveries in retry on the restarted replica, each at most two retries 31 s apart | a customer reports a missed delivery |
| A crash between a session delete's commit and its event delete leaves that session's events (E4) (D41) | one session per crash; no API can reach them, since the session answers 404 | the DynamoDB plan, which moves deletes to the store's expiry |
| A sandbox whose networking cannot be read never starts, and its session waits on its tool call until a `user.interrupt` (CF-12) | 10 minutes of retries per work item | the networking read fails outside a Cloudflare or agentd outage |
| On Cloudflare under `unrestricted` networking, a placeholder in traffic other than HTTP on port 80 and HTTPS on port 443 reaches its host unchanged, so the call fails there (CF-5) | tools that call credentialed APIs on other ports or protocols; under `limited` the network refuses such traffic | a customer needs a credential on another port |
| The Sandbox SDK and backups need the `durable_object` scheduling policy, in public beta (G6) | CF-4's tar-to-bucket fallback | the policy leaves beta, or breaks |

### Load test plan

`perf/` (k6) drives N sessions against the scripted model with 2 to 8 loop workers, and records step-start latency,
claim contention, Postgres statements per second, connections, the log size per step, compaction calls and model
latency. Runs: a steady run; a loop worker killed mid-step; a workspace at its model limit; the account-wide budget
full; long sessions that cross both compaction thresholds. It runs by hand (D55), and its results go on the PR that
changes the loop.

## Audit of this plan

Inventory: the 2026-11-06 inventory of the runtime on 88ab967 (a first pass by reading `work`, `sessions`,
`edge/auth.rs`, `sandbox_work.rs`, `harness.rs` and the migrations; a second, independent pass of 35 patterns, from
`WorkScope` with 22 hits to `SKIP LOCKED` with 0; the reconciliation added the harness reading the 412 detail at the
wrong path, interrupts drained in FIFO order, the conformance suites polling with a workspace key, and three area
audits' findings). A second pass over `git diff 88ab967 origin/main -- crates harness docker` (21 files, all in
`store-postgres`, `docker/sandbox/README.md`) changes no runtime file; it adds that new tables record their writer
through the connection settings from history PR #41. A third pass, for the 2026-11-08 additions, read the files they
touch and their sizes: `vaults/src/service.rs` (304 lines), `store-postgres/src/entities/vaults.rs` (295),
`vaults/src/store.rs` (84), `vaults/src/routes.rs` (136), `deployments/src/service.rs` (308), `deployments/src/types.rs`
(318), `api/src/deps.rs` (181), `sessions/src/service/lifecycle.rs` (162), `shared/src/limits/models.rs` (69),
`secrets-aws/src/name.rs`; and checked what exists: session update already refuses `vault_ids`; session create checks no
vault; credential update replaces the whole `auth`, so `token_endpoint` and the expiry change with it; no
`mcp_oauth_validate` route; `agent.thread_context_compacted` is already an event type; the model catalog holds ids
only; `PausedReason` has only `manual`.

Removal sites for RM2 and RM3 (first pass: launch, runtime and egress identifiers, 23 files and about 100 hits;
second pass: workspace members and dependencies, 13 hits; the second pass added `docker/sandbox/Dockerfile`
building `sandbox-worker` and the api crate's dependencies on `egress-proxy` and `sandbox-docker`):

| Site | What it held | Plan |
|---|---|---|
| `api/src/sandbox_work.rs` (12 hits) | issues work and egress settings for each sandbox | RM2 removes it; L7 queues work instead |
| `api/src/egress.rs`, `api/src/egress/admin.rs` (17) | registers sessions with the egress service | RM3 |
| `api/src/config/sandbox.rs`, `config/runtime.rs` (14) | sandbox and runtime settings | RM2 |
| `api/src/state.rs`, `backends.rs` (15) | wire the runtime, the issuer and egress | RM2, RM3 |
| `sessions/src/service.rs`, `service/sandbox.rs`, `service/lifecycle.rs`, `lib.rs`, `record.rs`, `harness.rs` (13) | launch and stop sandboxes; `SandboxWork` | L7 replaces launch with queueing; RM2 removes the rest |
| `vaults/src/egress.rs` (4) | hands vault credentials to the egress service | RM3 (D28: placeholders travel in the work secret instead) |
| `crates/egress/` (14), `crates/adapters/egress-proxy/` (2) | the egress service and proxy | move to `agentd-worker` (RM3) |
| `crates/adapters/sandbox-docker/` (9), `crates/sandbox-worker/` | the Docker runtime and relay | move to `agentd-worker` (RM2) |
| `Cargo.toml` members and deps, `api/Cargo.toml`, `docker/sandbox/Dockerfile` | build them | RM2, RM3 |

| Source | Result |
|---|---|
| `~/.claude/CLAUDE.md` | PASS: separate spec, migration and code PRs; `gh stack`; no footer; no em dashes; never push `main` or merge. |
| `rules/planning-phase.md`, `plan-audit` | PASS: inventory, second pass, plan, this audit, questions to the user one at a time. |
| `rules/planning-questions.md` | PASS: every new table is a migration PR the user approves (`mcp_connections` and the checkpoint index follow D32 and D31); access checks read one row; no file over 200 lines grows (W7 splits `edge/auth.rs` into `reach.rs`; PR 2 splits the vault and deployment files before PRs 4 and 7 change them; new code lands in new files); `mcp_oauth_validate` is live's endpoint, not a derived field. |
| `rules/diagnose-before-patch.md` | PASS: the engine is restored, not rewritten; container code leaves agentd instead of growing beside it. |
| `rules/comment-policy.md` | PASS: no comments planned beyond the SQL claim notes. |
| `rules/auto-rerun-ci.md` | Not applicable: applies during the build. |
| Repo `CLAUDE.md` | Not applicable: agentd has none. |
| Memory: agentd parity, no SDK of our own, harness in sandbox, event log behind its port | PASS: the loop in agentd, workers outside, no agentd-only route; every event-log access goes through its port (`SessionEventReads` and `SessionEventLog`), so retention and session delete read sessions through their own store (E4). |
| `grill-me` ledger | PASS: no `ASSUMED` row. |
| `industry-practice` | PASS: section above; one departure from live (D24), with its reason; the handoff prompt for other models is beside live, not a departure from it. |
| `review/references/code-design.md` and its four parts | PASS: questions on models (`Session::mounts`), no `else`, files at most 200 lines. |
| `review/references/sql-transactions.md` | PASS: statements per operation; no subqueries; claims with `SKIP LOCKED`; a commit checks its claim first. |
| `review/references/architecture.md`, `system-design.md` | PASS: one path for `cloud` and `self_hosted`; no parallel route. |
| `review/references/checks.md`, script checks | PASS on this text; each PR runs them. |
| `build` (migrations, dependencies) | PASS: one migration PR, indexes on existing tables built `CONCURRENTLY`; the Java SDK from the version catalog. |
| `test` | PASS: each requirement row names its test in its PR. |
| `tech-writing-style`, `no-em-dashes` | PASS: terms defined above; no em dashes; the design stated as fact. |
| `pr-body` | PASS: each PR's body carries these IDs. |
| `tosspaper-testing` | Not applicable as written (tosspaper's stage); each agentd PR records its local and CI verification. |
| SRE skills | PASS: SLOs, sizing, scale-up triggers with their signals and thresholds, accepted risks, load test plan, the merge gate (D45), the 2026-11-06 review's findings answered (signals over Valkey, no held lease, one retry layer, a lapsed `stopping` item served as `stopped` on read, autoscaling on queue depth). |
