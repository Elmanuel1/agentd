# Requirements: agent gaps

**Date:** 2026-12-27
**Format:** EARS (Easy Approach to Requirements Syntax). Each requirement uses one pattern:

| Pattern | Template |
|---|---|
| Ubiquitous | The `<system>` shall `<response>`. |
| Event-driven | When `<trigger>`, the `<system>` shall `<response>`. |
| State-driven | While `<state>`, the `<system>` shall `<response>`. |
| Unwanted behaviour | If `<condition>`, then the `<system>` shall `<response>`. |

**Systems:** *the API* (agentd serving requests), *the loop* (agentd's loop workers), *the dream runner* (the task on
`loop` and `all` replicas that moves dreams forward), *the sandbox image* (`agentd-worker`'s image).

**Terms:**
- **Live:** Anthropic's hosted Managed Agents API.
- **Mount:** the sandbox folder a memory store is synced to.
- **Started mark:** the private note on an `agent.mcp_tool_use` event that says its call was sent.
- **Input store, output store:** the memory store a dream reads, and the one it writes.
- **Pass:** one claimed run of the dream runner on one dream.
- **Claim:** the `due_at` value a pass last wrote, its lease renewals included; the pass holds the dream while the row still has it.

**Build order:** this spec, then the sandbox image, then memory, grader and MCP, then Dreams. The fault tests of the change feed need none of these and come right after this spec.

Source decisions: [decisions.md](decisions.md). Evidence: [dependencies.md](dependencies.md). The decision record for
Dreams: [ADR 0001](adr/0001-dreams-as-one-job.md).

## Memory stores (D5 to D7)

| ID | Requirement |
|---|---|
| AG-1 | When a session is created with a memory store, the API shall store and return the resource with the fields of dependencies A1, `access` set to `read_write` when left out. |
| AG-2 | The API shall set each store's `mount_path` to `/mnt/memory/<slug>`, in request order, by the rules of dependencies A2 to A4. |
| AG-3 | If a create names a store twice, an archived store, a missing store or more than eight stores, then the API shall refuse it with the status and text of dependencies A5. |
| AG-4 | While a session has memory stores, the loop shall describe each in the system prompt of every thread, the grader's included: name, `mount_path`, access mode, description and instructions. |
| AG-5 | The loop shall say in that text that a `read_only` store cannot be changed. |
| AG-7 | If a session resource is read or deleted by id, then the API shall find no memory store by it, since a store's resource has no id. |
| AG-6 | The sandbox image shall hold `/mnt/memory`, writable by the worker's user. |

## Grader (D8 to D11)

| ID | Requirement |
|---|---|
| AG-10 | When a `user.define_outcome` with a rubric file is accepted, by `events send` or at session create, the API shall store the event with the file's text as a `text` rubric. |
| AG-11 | If the rubric file is missing, deleted or expired, then the API shall answer 400 ``rubric file `<id>` not found`` and store nothing. |
| AG-14 | If an outcome's rubric file has no `file_id`, then the API shall answer 400 `<field>.<i>.rubric.file_id: value is required`, where `<field>` is `events` or `initial_events`. |
| AG-15 | The stored `user.define_outcome` event shall have no file form of a rubric, so that no step can grade against an unread file. |
| AG-12 | If a grade says `satisfied` and any criterion is not marked met, then the loop shall record the round as `needs_revision`, or `max_iterations_reached` on the last round. |
| AG-13 | If a grade's `result` is not `satisfied`, `needs_revision` or `failed`, or a `satisfied` or `needs_revision` grade lists no criterion, then the loop shall ask the grader for its grade again, as it does for a reply with no grade. |

## MCP calls (D12 to D14)

| ID | Requirement |
|---|---|
| AG-20 | When the call's server is open and before the loop sends the call, the loop shall commit the started mark on that call's event, together with the previous call's result where that is not yet committed. |
| AG-21 | If a step finds an unanswered MCP call that carries a started mark, then the loop shall not send it, and shall commit an `agent.mcp_tool_result` with `is_error` true and the text `The connection was lost after this call was sent, so it may have run. Check its effect before calling it again.` |
| AG-22 | If a server refuses a sent call with a 404 for its ended session and the reconnect is put off or fails in agentd itself, then the loop shall remove the started mark before the step ends. |
| AG-25 | If opening a call's server fails or is put off, then the loop shall set no started mark on that call. |
| AG-26 | When a call's server is not open, the loop shall commit the previous call's result before it opens the server. |
| AG-27 | When a `user.interrupt` or a denying `user.tool_confirmation` answers an unanswered MCP call that carries a started mark, the loop shall answer that call with `is_error` true and the text `This call was stopped after it was sent, so it may have run. Check its effect before calling it again.` |
| AG-28 | If a call already has a result, or its session is archived, when the loop commits its started mark, then the loop shall set no mark, shall not send the call, and shall still commit the previous call's result, subject to AG-64. |
| AG-64 | When the loop commits an `agent.tool_result` or `agent.mcp_tool_result`, the loop shall leave each call with one such event: the one already committed, else the first in the commit. A `user.tool_result` or a confirmation does not count as one. |
| AG-81 | When the loop takes an interrupt together with denials or a cloud session's tool results, the loop shall commit the denials' answers and those tool results with the interrupt's own answers, and shall send no denied call that is not already sent. |
| AG-29 | If a call's started mark was set after a step that answers it for the client read the call, then the loop shall commit nothing of that step and run it again at once. |
| AG-62 | If refreshing a server's tool list fails after the server answered a call, then the loop shall still commit that call's result. |
| AG-23 | If the loop's claim is gone when it commits the started mark, then the loop shall not send the call. |
| AG-24 | The API shall return no started mark on any route or stream, and shall send no event again on an open stream because its mark changed. |

## Dreams: the API (D15 to D17, D22)

| ID | Requirement |
|---|---|
| AG-30 | The API shall serve create, list, retrieve, cancel and archive under `/v1/dreams`, with live's fields, behind the beta header `dreaming-2026-04-21`. |
| AG-31 | When a dream is created, the API shall check the request against dependencies D2 and the model against the model catalog, store the dream as `pending` and return it. |
| AG-32 | If an `update_existing` create names a store that another `update_existing` dream still holds, then the API shall answer 409. A dream holds its store until its clean-up (AG-48) is done. |
| AG-33 | When a `pending` or `running` dream is canceled, the API shall, in that request, set it to `canceled` with `due_at` set to now, which ends any pass's claim, and interrupt its session. |
| AG-36 | When a `canceled` dream is canceled, the API shall return it unchanged. |
| AG-37 | If a `completed` or `failed` dream is canceled, then the API shall answer 400. |
| AG-34 | When an ended dream is archived, the API shall set `archived_at` if it is unset and return the dream. |
| AG-38 | If a `pending` or `running` dream is archived, then the API shall answer 400. |
| AG-35 | The API shall list dreams as dependencies D5 says. |

## Dreams: the run (D18 to D21)

| ID | Requirement |
|---|---|
| AG-40 | The dream runner shall claim due dreams with `FOR UPDATE SKIP LOCKED` under a 60 s lease it renews every 20 s while a pass runs, and keep no dream state in memory between passes. |
| AG-50 | The dream runner shall match every write to a dream's row on its claim, and shall check the claim before it creates the output store, a file, an agent, an environment or a session, or sends the first message. |
| AG-51 | If the claim is gone, then the dream runner shall stop the pass and leave the output store and the session as they are, since the next pass uses both. |
| AG-59 | If the claim is gone, then the dream runner shall archive or delete each agent, environment and file the pass created whose id the dream's row does not hold. |
| AG-60 | If the claim is gone and the dream has ended, then the dream runner shall also run the clean-up of AG-48 on what the row holds. |
| AG-57 | While a session is archived, the loop shall end its steps with no model call and no change to its status. |
| AG-61 | If a session is archived between a step's read and its commit, then the loop shall commit no step that changes the session's row. |
| AG-58 | The dream runner shall act as the organization, workspace and key that created the dream, kept in the dream's stored document and returned on no route. |
| AG-41 | When a dream starts with `create_new`, the dream runner shall create the output store under an id fixed when the dream was created and copy every note of the input store to it by path, counting a path already taken as copied, before the session starts. |
| AG-42 | When a dream starts, the dream runner shall render each input session as one text file, with thinking, usage and status events left out, and mount the files in the dream's session. |
| AG-43 | The dream runner shall save the ids of the dream's agent, environment and files on its row, and then create the dream's session under an id fixed when the dream was created, with no first message, the output store attached `read_write` and the agent and environment of decisions D19. |
| AG-63 | When the dream's session exists, the dream runner shall set the dream to `running` with its `session_id`. |
| AG-52 | While a dream is `running` and its session holds no message, the dream runner shall send the session its first message under an event id fixed when the dream was created, counting an id already in the session as sent, so that the session gets it once and no session works for a dream the row does not call `running`. |
| AG-44 | The dream's agent shall be told the rules of dependencies D7, with the caller's `instructions` after them. |
| AG-45 | When the dream's session is idle and its last `session.status_idle` has the stop reason `end_turn` and no `user.interrupt` was sent to it, the dream runner shall set the dream to `completed` with its outputs and the session's usage. |
| AG-46 | If the session is gone, terminated, interrupted, or idle with any other stop reason, then the dream runner shall set the dream to `failed` with `internal_error`. |
| AG-53 | If a dream has not ended 6 hours after it was created, then the dream runner shall set it to `failed` with `timeout`. |
| AG-47 | If the input store or an input session is missing when the dream starts, then the dream runner shall fail it with `input_memory_store_unavailable` or `input_session_unavailable`. |
| AG-54 | If the store of an `update_existing` dream is archived when the dream starts, then the dream runner shall fail it with `input_memory_store_unavailable`. |
| AG-55 | If any other step of the start is refused with a 4xx, then the dream runner shall fail the dream with `internal_error`. |
| AG-56 | Where a dream uses `create_new`, the dream runner shall read an archived input store as it reads a live one. |
| AG-48 | When a dream ends, canceled included, the dream runner shall find its session by the id fixed at create, interrupt it if it still runs, archive the session, its agent and its environment, and delete its transcript files, trying again until all are done. |
| AG-49 | If a dream was canceled while a pass ran, then the dream runner shall keep it `canceled`. |

## Faults (D25 to D29)

| ID | Requirement |
|---|---|
| AG-70 | If a Kafka partition moves between replicas while its records are handled, then the change feed shall have every record handled to success at least once. |
| AG-71 | While a topic is read by an ordered handler, the change feed shall start no record before the one ahead of it has succeeded, rebalances included. |
| AG-72 | If a partition leaves a replica and returns to it while an attempt runs, then the change feed shall not move the group's committed offset back. |
| AG-73 | If the broker, Debezium Server, Postgres or Valkey stops, crashes or hangs, then once it is back the change feed shall handle every change committed meanwhile, with no restart of agentd, except the writes a crashed Valkey had acknowledged and not yet saved (G1). |
| AG-74 | If a loop replica is killed during a step, then another replica shall finish the turn, and an MCP server shall see each call at most once. |
| AG-75 | If the replica that runs a dream's pass is killed, then another replica shall finish the dream with one output store and one session. |
| AG-76 | If a record of the change feed cannot be read as a change and is not a tombstone, a truncate or a heartbeat, then the change feed shall log one `ERROR` that names its topic and position, and shall go on to the next record. |
| AG-77 | While a replica that is running and reaches Valkey handles a pass of an ordered stream, however long the pass takes, the change feed shall give that stream's entries to no other replica. If the replica finds its lease gone, then it shall start no further entry of that pass. |
| AG-78 | When the replication slot is lost and the steps of `docs/history.md` ("After a lost slot") are done, the change feed shall handle every change committed after them. |
| AG-79 | If a consumer group or its offsets are gone, on Kafka or Valkey, then the change feed shall read again from the oldest record kept, send a repeated webhook with its first `webhook-id`, and leave each schedule at its last change. |
| AG-80 | If Kafka refuses an offset commit, then the change feed shall log one `WARN` that names the topic, partition and offset. |

## Industry practice

| Pattern | Source | Here |
|---|---|---|
| A call that cannot be made idempotent is not blindly retried; its state is checked first | AWS Builders' Library, "Making retries safe with idempotent APIs"; Temporal, activity idempotency | Followed (AG-20 to AG-22). MCP has no idempotency key (C1), so the model does the check. |
| Record intent before the side effect | Write-ahead logging, PostgreSQL documentation chapter 28 | Followed: the mark commits before the call. |
| Resolve a reference when the request is accepted | Live (B2) | Followed (AG-10). |
| Jobs as rows claimed with `SKIP LOCKED` | PostgreSQL `SELECT` documentation; agentd's step and work queues | Followed (AG-40). |
| Untrusted text gets the fewest tools | OWASP LLM01, prompt injection; Anthropic's recipe (D7) | Followed (decisions D19). |

## Security

- Transcripts are untrusted. The dream's agent has no shell, web or MCP tool and its environment allows no outbound
  host, so text in a transcript cannot send data out. It can still write a false note, which is why `create_new` is the default.
- A dream reads only sessions and stores of the caller's workspace, by the workspace of its own row.
- `memory_store_org_limit_exceeded` and `input_memory_store_too_large` are never reported: agentd limits neither.
- A work token does not reach `/v1/dreams`. Transcript files expire after 7 days if a clean-up never runs.

## Accepted risks

| Risk | Bound | Reopens when |
|---|---|---|
| A crash between the started mark and the send reports a call that never ran as one that may have | one call per crash; the model checks and calls again | the MCP specification gains idempotency keys |
| An interrupt or a deny that commits between a call's started mark and its send does not stop the call | that one call; the model is told that it may have run (AG-27). Closing it means holding a database lock while the server answers | the MCP specification gains a way to cancel a call before it starts |
| A crash between creating a dream's agent, environment or file and saving its id leaves it behind | one of each per crash; none runs anything, and files expire after 7 days | rows left behind are seen in use |
| A crash after creating a dream's session, while a cancel's clean-up finishes, leaves the session behind | one per crash; it holds no message, so nothing runs | sessions left behind are seen in use |
| A thread's step that is ending when its session is archived can still add its last events | that step's events; the status stays `terminated` and a call marked before the archive, or whose mark commits together with it, may still be sent | a client is seen to depend on `session.status_terminated` being last |
| With no worker polling the runtime queue, a dream stays `running` until its 6 hours pass | one dream; cancel ends it at once | live documents a queue limit |
| agentd's Dreams error texts and prompt may differ from live's (D8) | Dreams only | access to live's Dreams is granted |
| A replica frozen for longer than its lease or session timeout, in the middle of a schedule change, finishes that change when it wakes, over a newer one | one change per frozen replica; the deployment's next change corrects it | it is seen in use. The fix is a column on `schedules` that holds the last applied change's number |
| In a self-hosted session, a worker's `user.tool_result` that lands between the step's read of an interrupt and its commit leaves the call with that result and the interrupt's answer | each call whose result lands in that window, and with an environment or workspace key any later result too; the model reads the first of the two | clients are seen to break on it |

## Plan

### PR 1: this spec

Adds `.specs/agent-gaps/` and brings the runtime-parity rows on repeated MCP calls (D8, MC-25, its accepted risk, the
MCP cost row) in line.

### PR 2: sandbox image, in `agentd-worker` (AG-6)

| File | Change |
|---|---|
| `image/sandbox/Dockerfile` | create `/mnt/memory` with `/mnt/session`'s owner |
| the image check script | write a file under `/mnt/memory` as the worker's user |

It is deployed before PR 3 (D7). Open worker PR 11 rebuilds this image and needs the same folder; its owner session is
told.

### PR 3: memory, grader and MCP, one PR of ordered commits

1. **Splits, no behaviour change.** `sessions/types/resources.rs` (172 lines without imports): the memory store input
   and resource move to `types/memory_mount.rs`. `api/src/deps.rs` (176): the deployment dependencies move to their
   own file.
2. **Memory (AG-1 to AG-5, AG-7).** `SessionDeps` gains `memory_stores(ctx, ids)`. A new `sessions/service/attach.rs`
   checks and maps the resources, since `lifecycle.rs` has 187 lines. `session_grants.rs` reads the new resource type.
   `turn/prompt.rs` describes the stores.
3. **Grader (AG-10 to AG-15).** `SessionDeps` gains `rubric_text(ctx, file_id)`. `attach.rs` resolves rubrics for both
   entry points. `worker/rubrics.rs` and the `rubrics` argument of `rebuild`, `take`, `fit` and `conversation` (with
   their calls in `worker/tests.rs`) are removed, and the stored event type keeps only the text form. A new input type
   for client events takes both forms, in `types/requests.rs`, `routes/events.rs`, `service/events.rs` and
   `service/waiting.rs`; `api/src/deps.rs` and `tests/fired_creates.rs` build it; `attach.rs` turns it into the stored
   type. `turn/history/tests.rs` uses the text form. This lands before commit 4, so `turn/history.rs` (202 lines)
   shrinks before the mark passes through it. `grade.rs` checks the grade.
4. **MCP (AG-20 to AG-29, AG-57, AG-61, AG-62, AG-64, AG-81).** `mcp/servers.rs` (200 lines without imports) gives its
   open step a name of its own by moving it to a new file, so `worker/mcp.rs` opens the server, marks, then sends. The
   mark reaches the step through `history/builder.rs` and `history/unanswered.rs`. `StepWrite` (`sessions/steps.rs`)
   gains the notes to set or remove on stored events, applied in `loop_steps/land.rs` beside the `processed_at` stamp;
   `worker/write.rs`, `worker/keep.rs` and `tests/pg_steps.rs` build it. `sessions/live_feed.rs` skips an update to an
   event no client sent: the processed stamp changes only client events and a mark only `agent.mcp_tool_use`.
   `worker/take/cut.rs` and `worker/take.rs` pick the text of an interrupt and of a deny by the mark. `worker/step.rs`
   ends a step of an archived session before it reads the log's work (AG-57), and `loop_steps/land.rs` refuses a write
   when the session row it locked is archived, as for a lost claim, so the step is taken again when its lease runs out
   and then ends (AG-61, AG-57). The mark and every result of a call lock the call's event row first and check in a
   second statement, which under READ COMMITTED sees what the other committed. A write locks all its calls' rows,
   marks and results together, in one statement in log order, so two writes cannot deadlock. An `agent.tool_result` or
   `agent.mcp_tool_result` whose call already has one, in the log or earlier in the same write, is left out of the
   write and of its count of events, and the rest of the write lands (AG-64). The interrupt branch of
   `worker/session.rs` adds the answers its step took, which it leaves out today, to its commit (AG-81). A mark
   refused by AG-28 leaves the rest of its write to land. A write refused by AG-29 rolls back and releases the step,
   due at once. `sessions/tests/live_feed.rs` stamps a client event in place of an `agent.message`.

| Operation | Statements added |
|---|---|
| Session create with stores | one `SELECT` of the named stores |
| Outcome with a rubric file | one file row read and one content read, in place of the same reads on every step |
| MCP step with n calls | at most one commit per call more than today; each write is one `SELECT ... FOR UPDATE` of its calls' rows, ordered by `seq`, then for a mark one `UPDATE` that checks the call has no result and the session is not archived |
| Commit of results | the same `SELECT ... FOR UPDATE`, then one `SELECT` of the results those calls have, limited to the two result types and to events after the first of the calls, before the results are inserted |

Tests: conformance cases for AG-1 to AG-3, AG-7, AG-10, AG-11 and AG-14 with `ant`; the slug rules as a table test;
the prompt text for a `read_only` and a `read_write` store, on the primary and the grader's thread; grades that
contradict themselves, list nothing or name an unknown result; a Postgres test that kills a step after the mark and
asserts the server saw one call; two calls where the second's server fails to open or is put off, which keeps the
first's result and leaves no mark; a kill while the second's server opens, which keeps the first's result; a refused
call put off and then sent once; a lost claim that sends nothing; an interrupt while a call is out, after which the
call has one result, and one between two calls, which sends no second call; an interrupt that races a mark, in both
orders, with the later one waiting on the earlier's open transaction; a deny and an interrupt in one request, with the
denied call out and with it waiting, and a tool result and an interrupt in one request of a cloud session, each on the
primary thread and on a child thread, and each again with a second interrupt, leaving one result per call and sending
no waiting call; two denies of one call in one request; an `allow` then a `deny` of one call, with the call before it
finished, and with the denied call finished; a step of an archived session with a message or an allowed call queued; a
session archived between a step's read and its commit, which stays `terminated`; a refused call whose reconnect fails
in agentd, which leaves no mark; a mark refused on an archived session; a replica killed with `SIGKILL` while an MCP
call is out, which another replica finishes (AG-74); a tool list refresh that fails after an answer; a mark set on an
event already streamed, which the stream and list neither show nor repeat.

Removed: the `id` on a session's memory store resource (live has none, A1), and rubric files read at grading time.

### PR 4: Dreams (AG-30 to AG-56, AG-58 to AG-60, AG-63)

- **Migration.** Drop `dream_runs`. On `dreams`, drop `name`, add `due_at timestamptz` (null once nothing is left to
  do) and `archived_at timestamptz`, an index on `due_at` where it is not null, and a unique index on the workspace
  and store of `update_existing` dreams whose `due_at` is not null (AG-32). Remove `dream_runs` from the feed's table
  list in `docker/debezium/application.properties`, and have `tests/debezium_include.rs`, which reads the migrations'
  text, leave out dropped tables and count 21.
- **Crate `dreams`.** `types.rs`, `service.rs` (264 lines today) and `store.rs` are rewritten as `types`, `service`,
  `routes` and `store`, each under 200 lines; `fire.rs` is deleted. New `runner.rs` (claim and pass), `start.rs`
  (copy, files, session), `finish.rs` (end and clean-up), `transcript.rs` (rendering) and `prompt.md`.
- **Memory crate.** An internal store create takes the store's id and treats an existing one as made (AG-41).
- **Sessions crate.** An internal send takes the event's id. The primary key of `session_events` holds the session and
  the event id, so a second send of the first message is refused and counts as sent (AG-52). The dream's stored
  document keeps the id.
- **Store adapter and tests.** `store-postgres/src/entities/dreams.rs` and `schema.rs` follow the tables;
  `tests/pg_organizations.rs` inserts the new shape. `deployments/routes.rs` and `shared/ports/scheduler.rs` stop
  naming dreams as a fire kind.
- **Assembly.** `state.rs` builds the module; the runner starts beside the loop workers.

| Operation | Statements |
|---|---|
| Create, retrieve, list | one each |
| Cancel | one `UPDATE` matched on `pending` or `running`, one read when it matches no row, and the interrupt's event write |
| Archive | one `UPDATE` matched on an ended status, which leaves `due_at` alone, and one read when it matches no row |
| Claim | one `UPDATE ... RETURNING` over a `FOR UPDATE SKIP LOCKED` CTE |
| Start | one read per input session's events; one read and one write per note copied; one insert each for the store, agent, environment and session; one file write per transcript; claimed `UPDATE`s of the row |
| Pass while running | the claim, one session read, one read of its messages, interrupts and last idle event, and one `UPDATE` of `due_at`, every 30 s per dream |
| Clean-up | one session read and an interrupt if it runs; one archive each for the session, agent and environment; one delete per transcript; one claimed `UPDATE` |

`dreams` is a table the change feed carries, so each `UPDATE` also emits one change record: four a minute for a
running dream. A pass's renewals and writes run one after the other, since each sets the claim the next one matches.

Tests: conformance with `ant beta:dreams`; two runners and one dream; a kill at each point of the start, asserting one
store, one session and every note; cancel in each status and during a pass, asserting no session is left at work and
the dream stays `canceled`; two passes copying one store; a client's interrupt; an archived input under each
`output_behavior`; a pass running as its creator; archive in each status; a runner stopped between its claim check and
the first message, whose claim is taken and which then sends, asserting one first message; a stalled runner whose
claim was taken, asserting the next pass's store, session and files survive and the first's spare agent does not; 409
on one store until clean-up is done; a runner killed with `SIGKILL` during its pass (AG-75); each failure of AG-46,
AG-47 and AG-53 to AG-55; nothing left after clean-up; the prompt's rules with the caller's `instructions` after them;
the transcript's rendering; a scripted model run from create to `completed`.

Removed, none ever served: the cron schedule, pause and unpause, run records, the proposer, the review gate, and
`content_at_path` in the memory crate, whose only caller is the gate. `tests/pg_fires.rs` loses its dream case.

### PR 5: fault tests of the change feed (AG-70 to AG-73, AG-76, AG-78 to AG-80)

It needs no other PR and is built first after this spec, so that later PRs land on a tested feed. AG-74 is tested in
PR 3 and AG-75 in PR 4, in the job this PR adds. AG-77 is PR 6. This PR's first commit moves `Changes`, the reader of
a table's changes, out of `signals-valkey/src/changes.rs` (200 lines without imports) into a new
`signals-valkey/src/changes/table.rs`, where the changes of AG-76 land.

| File | Change |
|---|---|
| `.github/workflows/ci.yml` | a `faults` job with its own Postgres, Kafka, Debezium Server and a Valkey with `appendonly yes` and `appendfsync always`, so that a killed Valkey loses nothing; Kafka checks retention each second; the test job drops `AGENTD_FAULT_TESTS` and `AGENTD_POSTGRES_CONTAINER`, which no test reads |
| `changes-kafka/tests/rebalance.rs` | the rebalances below, on topics of three partitions and of one |
| `api/tests/feed_faults.rs`, `api/tests/feed_faults/kit.rs` | the outages and the lost or refused data below, on Kafka and again on Valkey Streams |
| `Cargo.toml`, `Cargo.lock` | `rdkafka` 0.40, which bundles librdkafka 2.16.0, past the fixes for a crash when a consumer closes while Kafka is down and for a client that keeps asking brokers that are gone (E9) |
| `changes-kafka/src/client.rs`, `changes-kafka/src/lib.rs` | a commit callback that logs a refused commit (AG-80); `group.protocol=classic` set by name (E11) |
| `shared/src/ports/changes/delivery.rs`, `changes-kafka/src/retry.rs`, `signals-valkey/src/changes/table.rs` | the error of AG-76, where such a record is passed over with no log line today. `retry.rs` tells a value that is not UTF-8 from a missing one; the Valkey reader names the stream with the entry, and takes the bare text `default`, which Debezium writes for a tombstone (G4), as one |

| Rebalance | How it is made |
|---|---|
| A replica joins, then leaves, under steady writes | a second and third consumer start and close |
| A replica dies without leaving | its process gets `SIGKILL`; the partitions move after a shortened session timeout (E1) |
| A replica hangs and comes back | `SIGSTOP` past the session timeout, then `SIGCONT`, while the next owner commits; the committed offset does not fall (AG-72) |
| A partition leaves and returns during one attempt | a second consumer joins and leaves while a handler is held open on a topic of three partitions; the test first asserts that the held partition moved and came back (AG-72) |
| Replicas are replaced one by one | three consumers restart in turn, as a rolling deploy does |

| Outage | How it is made |
|---|---|
| Kafka, Debezium Server, Postgres, Valkey | `docker stop`, `kill` and `pause`, each while sessions, webhooks and schedules change; on the Valkey feed, Postgres and Valkey are each paused for 10 s, so that the pause, the read of up to 5 s before it and the handling fit in the 30 s lease; a pass that outlives the lease is AG-77 (PR 6) |
| Kafka down past Debezium's own wait | `docker stop` for 90 s; the test records whether Debezium's container restarted, which its documentation does not say |
| Cut connections | `pg_terminate_backend` on every client connection |
| Kafka is down while a reader closes (E9) | the broker paused, then a reader dropped; the process lives and the feed resumes |

| Lost or refused data | How it is made |
|---|---|
| The slot is lost (F1, F2) | `max_slot_wal_keep_size` at 16 MB, Debezium stopped, more WAL than that written, a `CHECKPOINT`, a wait for `wal_status = 'lost'`, then the steps of `docs/history.md` (AG-78) |
| Debezium's offsets are lost, its slot is not (F3) | the row of `debezium_offsets` deleted while Debezium is stopped. The documentation does not settle the result: the design needs every change committed meanwhile to arrive, and a result that differs is a bug to fix (D27) |
| The group's place is lost (E6) | the Kafka group deleted while agentd is stopped, and `XGROUP DESTROY` on Valkey while it runs (AG-79) |
| Records expire unread (E5) | the topic's `retention.ms` shortened while agentd is stopped; the feed goes on from the oldest record kept, and the missing events are in the session's events list |
| A topic is deleted and made again | `kafka-topics.sh --delete` under a running agentd, and the topic made again after the 10 s in which agentd reads the topics; the records written after it are handled |
| A record is too large (E7) | the agents' topic given a `max.message.bytes` below one agent's record; the test shows that the feed stops, that the slot's retained WAL grows, and that raising the limit moves it on |
| A record cannot be read | on both feeds a value that is not JSON and one with no `op`, and on Kafka bytes that are not UTF-8, each logged once; a schedule change, whose outbox row is deleted, logs none (AG-76) |
| A commit is refused (E10) | the commit callback called with an error, in a unit test: a live refusal depends on which side sees the rebalance first (AG-80) |
| A read is refused (E12) | the consumer's `receive.message.max.bytes`, `fetch.max.bytes` and `message.max.bytes` below one record, then raised; the test asserts the read error, not a refused configuration, and that no change is missing |
| Valkey is full (G2) | `maxmemory` with `noeviction`, then raised; no change is missing |
| A large value is not in an update (F6) | an update that leaves a large `doc` unchanged on `sessions`, whose records carry whole rows |

These faults have no test, for the reason given:

| Fault | Why |
|---|---|
| A pass outlives the lease (G3), webhooks outlast the reclaim time (G5) | open PR 84 extends the lease before each entry and while one runs, handles a batch of webhooks together, with a test of each; PR 6 tests the rest of AG-77 |
| A broker is lost, an out-of-date replica leads | needs three brokers; production runs `min.insync.replicas=2` (`docs/configuration.md`) |
| Valkey fails over, or crashes within a second of a write with `appendfsync everysec` (G1) | the loss is documented by Valkey and in `docs/history.md`; `appendfsync always` or the Kafka feed closes the crash |
| Postgres fails over or has a major upgrade | needs two servers; both lose the slot, and AG-78 tests the recovery |
| A table is in `table.include.list` and not in the publication | production makes the publication by hand, so no test of the code sees it; `docs/configuration.md` gives the step |
| Consumers with another assignment strategy join the group (E13) | every replica sets the same one, and no other program reads in agentd's groups |
| Partitions are added to a topic in use (E8) | Kafka documents that a key's records can change partition; `docs/configuration.md` gains the rule to stop Debezium and let agentd read the topic to its end first |

After each fault the tests check that no change is missing, that an ordered topic was handled in order, that the
committed offset never fell, that each session event reached its live stream, that each webhook delivery reached its
receiver, and that a schedule's last change is the one in force. The exceptions are the fault itself: changes are
missing after a lost slot and after records expire, the offset falls when the group or the topic is deleted, and a
replica that wakes from a freeze can finish one old schedule change (accepted risks).

### PR 6: the lease of an ordered Valkey stream (AG-77)

Stacked on open PR 84, which holds the lease, and built without waiting for its merge. It adds one test to
`signals-valkey/src/changes/tests.rs`, against the test Valkeys that crate already uses: two readers of one ordered
stream, and the lease handed to the second between two entries of the first's pass. The first starts no further entry,
and every entry is handled in order. If PR 84 closes unmerged, this PR carries the lease as well and starts from
`main`.

### Overlaps with open pull requests

PR 84 and PR 116 change `worker/mcp.rs`, `worker/step.rs`, `loop_steps/held.rs` and `signals-valkey/src/changes.rs`.
PR 84 also changes `sessions/src/steps.rs`, with the signature of `defer`, meets AG-77, and adds migrations, so PR 4
numbers its own at merge time. PR 116 also changes `worker/rubrics.rs` and `dreams/fire.rs`, which this plan deletes,
`store-postgres/src/entities/dreams.rs`, `loop_steps/land.rs`, `worker/session.rs`, `write.rs`, `keep.rs` and
`request.rs`, `mcp/servers.rs` and `servers/open.rs`, `sessions/live_feed.rs`, `service/events.rs` and
`service/waiting.rs`, `api/src/deps.rs`, `session_grants.rs` and `routes/events.rs`, `deployments/routes.rs`,
`ports/scheduler.rs`, `changes-kafka/src` and `ports/changes/delivery.rs`. PR 84 and PR 88 change `api/src/state.rs`,
PR 84 changes `tests/pg_steps.rs`, and PR 86 and PR 88 change `ci.yml`. PR 86 and PR 116 change `mcp/client.rs`. PR 88
changes which models an agent may name, which AG-31 follows. Whichever merges second merges `main` in.

### Docs to reconcile after the code merges

`docs/development.md` (`AGENTD_FAULT_TESTS`), `docs/configuration.md` (a step run again after a crash; adding
partitions to a topic in use; the dreams module), `docs/architecture.md` (Dreams), `docs/history.md` (`dream_runs`),
`README.md` (the Dreams row), and in `.specs/runtime-parity/requirements.md` the three lines that say the loop reads
rubric files, the statement counts of the step commits and of an MCP step, and the "Lock order" row, which gains the
calls' event rows.

## Out of scope

`async_tools` (D2), the weekly quality check (D3), and recording file versions on a grade (D10).
