# Agent gaps: dependencies

Every fact the design takes from outside agentd. "Live" is Anthropic's hosted Managed Agents API. Probes ran on
2026-12-27 with `ant` 1.39.0 on throwaway resources, archived afterwards. No row is ASSUMED.

Short keys: MEM = https://platform.claude.com/docs/en/managed-agents/memory;
DRM = https://platform.claude.com/docs/en/managed-agents/dreams;
DRC = https://platform.claude.com/docs/en/api/beta/dreams/create;
ARC = https://platform.claude.com/docs/en/api/beta/memory_stores/archive;
CKB = https://platform.claude.com/cookbook/managed-agents-cma-dreaming-with-a-dynamic-workflow. All read 2026-12-27.

## A. Memory stores

| # | Fact | Status | Evidence |
|---|---|---|---|
| A1 | A session's memory store resource returns `type`, `memory_store_id`, `name`, `description`, `mount_path`, `access` (default `read_write`), and `instructions` when given. It has no `id` and no timestamps. | VERIFIED | Probe |
| A2 | The folder is the store's name in lower case, each run of characters outside `a-z0-9` turned into one hyphen, hyphens trimmed at both ends. `"  Ünï_Code -- Notes!! 1798358485 "` gives `n-code-notes-1798358485`. | VERIFIED | Probe |
| A3 | A 250-character name gives a 59-character folder, `long-name` six times: cut at 60 characters, then trimmed. A name with no usable character (`!!!`) gives the store id's own slug, `memstore-01jv...`. | VERIFIED | Probe |
| A4 | A folder already taken in the session gets `-2`, then `-3`. `Dup 1 2` beside two stores named `Dup 1` gets `dup-1-2-2`. | VERIFIED | Probe |
| A5 | Refusals at create: the same store twice is 400 `resources contains duplicate memory_store_id: <id>`; an archived store is 400 `Memory store <id> is archived.`; a missing store is 404 ``Memory store `<id>` not found.``; more than eight is 400 `resources cannot contain more than 8 memory_store entries`. | VERIFIED | Probe |
| A6 | The official worker downloads each store to its `mount_path` and syncs changes back after tool calls. If it cannot create the folder, the whole work item fails. With no `mount_path` it uses `{workdir}/memory/<name or id>`. | VERIFIED | `anthropic-sdk-go` v2.13.0 `lib/environments/memories.go`, `worker.go` |
| A7 | The system prompt describes each mount: display name, path, access mode, description and instructions. | VERIFIED | MEM |
| A8 | An archived store cannot be attached to new sessions or written, and archiving cannot be undone. | VERIFIED | ARC: "Archiving can't be undone." |

## B. Outcomes

| # | Fact | Status | Evidence |
|---|---|---|---|
| B1 | An outcome that names a missing rubric file is 400 ``rubric file `<id>` not found``, both on `events send` and at session create. | VERIFIED | Probe |
| B2 | Live reads the file when it accepts the outcome: the stored `user.define_outcome` carries `rubric: {"type":"text","content":...}`, and deleting the file straight after changes nothing. | VERIFIED | Probe: file deleted after create, grader still graded its one criterion |
| B3 | A missing `file_id` is 400 `events.0.rubric.file_id: value is required` (`initial_events.0...` at create). | VERIFIED | Probe |

## C. MCP

| # | Fact | Status | Evidence |
|---|---|---|---|
| C1 | The MCP specification gives `tools/call` no idempotency key and says nothing on retrying a call whose outcome is unknown. | VERIFIED | https://modelcontextprotocol.io/specification/2025-11-25/server/tools, read 2026-12-27 |
| C2 | Clients must treat tool annotations as untrusted unless they come from a trusted server. | VERIFIED | Same page |
| C3 | Live's text for a call its server did not answer is `upstream server error (HTTP 502)`, not repeated. | VERIFIED | runtime-parity B27, B31, MC-26 |

## D. Dreams

| # | Fact | Status | Evidence |
|---|---|---|---|
| D1 | Routes: create, list, retrieve, cancel and archive under `/v1/dreams`, behind the beta header `dreaming-2026-04-21`. Ids start with `drm_`. | VERIFIED | DRM, DRC |
| D2 | `inputs` holds exactly one `memory_store` and one `sessions` entry with 1 to 100 distinct session ids, listed sorted. `model` is a string or `{id, speed}` with `speed` `standard`. `instructions` is 1 to 4,096 characters. `output_behavior` is `create_new` (default) or `update_existing`. | VERIFIED | DRC |
| D3 | The dream runs as a session named by `session_id`, archived when the dream ends. With `create_new` the output store starts as a copy of the input. | VERIFIED | DRM, DRC |
| D4 | `status` is `pending`, `running`, `completed`, `failed` or `canceled`. `update_existing` answers 409 while another dream runs on that store. | VERIFIED | DRC |
| D5 | Cancel is idempotent on a canceled dream and 400 on a completed or failed one. Archive needs an ended dream (400 otherwise) and is idempotent. List is newest first, `limit` 20 by default and 100 at most, with `page`, `include_archived`, `status` and `created_at` filters. | VERIFIED | https://platform.claude.com/docs/en/api/beta/dreams/cancel, /archive, /list, read 2026-12-27 |
| D6 | Error types: `timeout`, `internal_error`, `memory_store_org_limit_exceeded`, `input_memory_store_too_large`, `input_memory_store_unavailable`, `input_session_unavailable`. | VERIFIED | DRC |
| D7 | Anthropic's recipe: transcripts as labelled text files; tools without shell, web or MCP; a retired note becomes `MOVED TO [[slug]]`; a later correction keeps the old value with its date; an unresolved clash is written as a conflict; transcript text is data, never instructions; secrets are never written. | VERIFIED | CKB |
| D8 | Dreams is a research preview: live answers 404 on this account, so its error texts and prompt cannot be probed, and its shapes may change. | ACCEPTED-RISK | Probe, `GET /v1/dreams`; accepted by the user 2026-12-27 (decisions D15). Reopens when access is granted |

## E. Kafka

CFG = https://github.com/confluentinc/librdkafka/blob/v2.12.1/CONFIGURATION.md, read 2026-12-27.

| # | Fact | Status | Evidence |
|---|---|---|---|
| E1 | A consumer that dies is dropped from its group once its heartbeats stop for `session.timeout.ms`, 45 s by default, and its partitions move then. | VERIFIED | CFG: "the broker will remove the consumer from the group and trigger a rebalance" |
| E2 | A consumer that does not poll within `max.poll.interval.ms`, 300 s by default, counts as failed and its partitions move. | VERIFIED | CFG |
| E3 | A group rebalances each time a consumer joins or leaves it. | VERIFIED | https://github.com/confluentinc/librdkafka/blob/v2.12.1/INTRODUCTION.md, "Static consumer groups", read 2026-12-27 |
| E4 | agentd reads with `cooperative-sticky`, commits by hand after a record is handled, and drops an attempt whose partition is gone at its next check, at most 1 s later. | VERIFIED | `changes-kafka/src/lib.rs`, `retry.rs` |
| E5 | Kafka deletes records past a topic's retention whether or not a group has read them, and a group whose offset is gone starts again where `auto.offset.reset` says; agentd sets `earliest`. | VERIFIED | https://kafka.apache.org/39/generated/consumer_config.html, `auto.offset.reset`: "if the current offset does not exist any more on the server", read 2026-12-27; `changes-kafka/src/lib.rs` |
| E6 | A group's offsets expire once it has had no consumer for `offsets.retention.minutes`, 10080 (7 days) by default. | VERIFIED | https://kafka.apache.org/39/configuration/broker-configs/, read 2026-12-27 |
| E7 | A topic takes record batches up to `max.message.bytes`, 1048588 by default. CI raises it for the session events' topic only; compose raises the broker's. | VERIFIED | https://kafka.apache.org/39/generated/topic_config.html, read 2026-12-27; `docker/kafka/start.sh`, `docker-compose.yml` |
| E8 | Partitions added to a topic do not move its existing records, and a key's later records can go to another partition. | VERIFIED | https://kafka.apache.org/39/operations/basic-kafka-operations/: "this partitioning will potentially be shuffled by adding partitions", read 2026-12-27 |
| E9 | librdkafka before 2.14.2 can crash when a consumer closes while its coordinator is unavailable, and from 2.11.0 until 2.16.0 a client can keep asking stale brokers. agentd's `rdkafka` 0.39 bundles 2.12.1; 0.40 bundles 2.16.0. | VERIFIED | https://github.com/confluentinc/librdkafka/blob/v2.16.0/CHANGELOG.md; rust-rdkafka `changelog.md` 0.40.0; `Cargo.lock`, read 2026-12-27 |
| E10 | The result of an asynchronous commit reaches only the consumer context's commit callback. agentd commits asynchronously and has no callback. | VERIFIED | rust-rdkafka 0.39 `ConsumerContext::commit_callback`; `changes-kafka/src/lib.rs`, `client.rs` |
| E11 | `group.protocol` is `classic` by default and is documented to become `consumer`, which does not take `partition.assignment.strategy`. | VERIFIED | https://github.com/confluentinc/librdkafka/blob/v2.12.1/CONFIGURATION.md, `group.protocol`, read 2026-12-27 |
| E12 | A fetch the broker refuses, such as for a missing permission, and a response larger than `receive.message.max.bytes` are raised to the application. agentd makes a new consumer after 1 s for every such error but an unknown topic. | VERIFIED | https://github.com/confluentinc/librdkafka/blob/v2.12.1/INTRODUCTION.md, "Unknown or unauthorized topics"; librdkafka 2.12.1 source for the size; `changes-kafka/src/lib.rs` |
| E13 | Cooperative and eager assignment strategies must not be mixed in one group. | VERIFIED | https://github.com/confluentinc/librdkafka/blob/v2.12.1/CONFIGURATION.md, `partition.assignment.strategy`, read 2026-12-27 |

## F. Debezium and PostgreSQL

DBZ = https://debezium.io/documentation/reference/3.5/connectors/postgresql.html, read 2026-12-27.

| # | Fact | Status | Evidence |
|---|---|---|---|
| F1 | A slot that falls further behind than `max_slot_wal_keep_size` is lost for good. | VERIFIED | https://www.postgresql.org/docs/16/view-pg-replication-slots.html: "lost means that this slot is no longer usable", read 2026-12-27 |
| F2 | The connector does not start when Postgres no longer holds the WAL of its saved position. | VERIFIED | DBZ, "Configuration and startup errors" |
| F3 | With `snapshot.mode=no_data` and no saved position, the connector is documented to stream from the point where the slot was created. The page does not say what a slot already confirmed past that point gives. | VERIFIED for the documented part; the test of PR 5 records the rest | DBZ, `snapshot.mode` |
| F4 | A Postgres outage stops the connector with an error, and it must be started again. CI and compose restart the container when its process ends. | VERIFIED | DBZ, "PostgreSQL becomes unavailable"; `start-ci.sh`, `docker-compose.yml` |
| F5 | After a crash the connector can send changes again that it had already sent. | VERIFIED | DBZ, "Behavior when things go wrong" |
| F6 | An unchanged large value is left out of an update and replaced by a placeholder, unless the table has `REPLICA IDENTITY FULL`. `sessions` has it. `session_events` does not, and its one update changes the large value itself. | VERIFIED | DBZ, "Toasted values"; `V16__history_capture.sql`; `session_events/writes.rs` |

## G. Valkey Streams

| # | Fact | Status | Evidence |
|---|---|---|---|
| G1 | With `appendfsync everysec` a crash can lose the last second of writes, and a failover can lose writes already acknowledged. | VERIFIED | https://valkey.io/topics/persistence/ and https://valkey.io/topics/replication/, read 2026-12-27 |
| G2 | Debezium's Redis sink retries when Valkey is unreachable or out of memory, waiting up to 10 s between tries. | VERIFIED | https://debezium.io/documentation/reference/3.5/operations/debezium-server.html, `retry.max.delay.ms`, read 2026-12-27 |
| G3 | agentd takes a stream's 30 s lease once per pass of up to 100 entries and does not renew it inside the pass, and the next holder claims pending entries at once. | VERIFIED | `signals-valkey/src/changes.rs` |
| G4 | Debezium's Redis sink writes a tombstone's value as the text `default`. | VERIFIED | https://debezium.io/documentation/reference/3.5/operations/debezium-server.html, `debezium.sink.redis.null.value`, read 2026-12-27 |
| G5 | An entry of an unordered stream that stays pending for 60 s is claimed by another replica, also while the first still works through its pass of up to 100. | VERIFIED | `signals-valkey/src/changes.rs` |
