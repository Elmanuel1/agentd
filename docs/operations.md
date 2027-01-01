# Operations

How to run agentd and what to watch. Every setting is in `configuration.md`; every metric, span and log line in
`observability.md`; the change feed's records and slot runbook in `history.md`. agentd exports metrics over OTLP and chooses no
monitoring backend: the alarms below are for whatever backend the deployment runs.

## Roles

One binary serves three roles, chosen with `AGENTD_ROLE`:

| Role | Runs | Scale on |
|---|---|---|
| `api` | the HTTP API, event streams, event retention | request rate and open streams |
| `loop` | loop workers only; every route answers 404 | `agentd.loop.steps_due` |
| `all` | both, for a single replica or a small deployment | either |

Once an hour, one replica (under the advisory lock `cleanup_sweep`) removes every secret no `credentials` row
names and every blob no `files`, `skill_versions` or `memory_versions` row names, leaving anything written in the
last 24 hours and any key not in the form agentd writes (a typed id for each vault, credential, file, skill,
memory store and version): it retries a removal that failed after a delete committed. The first run is an hour
after the process starts. Each run logs `sweep: removed the secrets
and blobs no row names` at `INFO` with the counts, and a failed run `warn`s and is tried again the next hour.

Every role runs the fire workers and the change feed's handlers (schedules, webhooks), and either ticks
the built-in scheduler (`AGENTD_SCHEDULER=postgres`) or runs agentd's Temporal worker (`temporal`). Replicas hold nothing between requests or steps, so any number of each role run side by side
and any one of them can stop at any time.

## A deployment

- Postgres with `wal_level=logical`, migrated with Flyway from `crates/adapters/store-postgres/migrations`.
- Valkey (standalone, or a cluster with `AGENTD_VALKEY_CLUSTER=true`) for the sessions' live streams, the
  signals between replicas and the model budget.
- The change feed: Debezium Server, one instance, into Kafka (`AGENTD_KAFKA_BROKERS`) or Valkey Streams, set up
  as `configuration.md`'s change feed section says.
- S3 for blobs. Vault credentials are sealed in Postgres under `AGENTD_SECRET_KEYS` by default, or kept in
  Secrets Manager or SSM Parameter Store under a KMS key (`AGENTD_SECRETS`).
- The keys from the environment (`AGENTD_API_KEY_PEPPERS`, `AGENTD_WORK_TOKEN_KEYS`, `AGENTD_SECRET_KEYS` on
  the Postgres store and for webhooks), a model provider key and `AGENTD_API_BASE_URL`. Each organization's
  webhook endpoints are made with `agentd webhook-endpoints create`, run as a job.
- Core dumps off on agentd's hosts: a replica holds the master keys and the opened webhook secrets in memory.
- At least two `api` replicas behind the load balancer and two `loop` replicas, or two `all` replicas.
- On Kubernetes, the Helm chart in `deploy/helm/agentd`; `kubernetes.md` has its values and a local kind setup.

A `self_hosted` environment's tools run on the customer's worker (`ant beta:worker poll` or the SDK's
`EnvironmentWorker`), which polls the environment's work queue.

## Signals

| Signal | Threshold | What it means, and what to do |
|---|---|---|
| `agentd.loop.steps_due` (max across replicas) | above 0 for 5 minutes while the loop replicas' memory is at `AGENTD_MEMORY_TARGET` | steps wait for memory: add `loop` replicas, or raise their memory limit |
| `agentd.loop.step_wait` p95 | above 5 s for 10 minutes | the same, seen as latency; check the workspace cap (`AGENTD_MODEL_CONCURRENCY_PER_WORKSPACE`) when one workspace dominates |
| `agentd.loop.model_call_duration` with outcome `error` | above 5% of calls for 10 minutes | the provider fails or rate-limits: check its status, `AGENTD_MODEL_RPM` and `AGENTD_MODEL_ITPM` |
| `agentd.loop.turns` with stop reason `retries_exhausted` | above 1% of turns for 15 minutes | turns end on model errors: the same as above |
| `agentd.loop.compactions` with outcome `failed` or `no_summary` | above 10% of compactions for 30 minutes | threads grow to the window with no summary: check the provider's compaction support for the model |
| `agentd.loop.mcp_calls` with outcome `unreachable` | above 10% for 15 minutes | MCP servers fail: usually one tenant's server; check the `session.error` events and the `is_error` `agent.mcp_tool_result` events for its name |
| `agentd.net.refused` (by `path`, `organization`) | any | agentd refused to connect because a URL resolved to an internal address: someone may be probing the internal network. The `WARN` line `net: refused an internal address` names the `path`, `organization`, `workspace`, `resource`, `host` and internal `ip`, and the `api_key` only for `mcp_validate` (the key that asked for the check). Find the key that set the URL from the resource's insert: see [A refused internal address](#a-refused-internal-address). Revoke the key if the activity is not legitimate. A `webhook` refusal has no key: its endpoint was made by `agentd webhook-endpoints` (actor `operator`), so look in the audit records of the job or host that ran the command |
| `http.server.request.duration` 5xx ratio | above 1% for 5 minutes | the API fails: read the `request failed` log lines and their spans |
| `db.client.connection.pending_requests` | above 0 for 5 minutes | the pool is saturated: raise `AGENTD_DB_POOL_SIZE` or add replicas within the database's connection limit |
| Slot, Debezium health, feed backlog | as `configuration.md`'s change feed section says | the change feed stalls: schedules, webhooks and open event streams wait until it moves again |
| `agentd.stream.delivery_lag` p99 | above 1 s for 10 minutes | events read from the live stream reach open streams late (fills from the log are not measured; see `agentd.stream.fills`): check the feed backlog and Debezium health first, then Valkey's latency |
| `agentd.stream.fills` with source `postgres` | above 1 a second across replicas for 15 minutes | tails read Postgres for what their live streams no longer hold: the feed stalled past the live streams' 5 minutes, or a session outran its 100 kept entries |
| Valkey `used_memory` | above 80% of `maxmemory` | a full Valkey refuses the feed's appends and the feed stalls: add memory as `configuration.md`'s "Live streams" sizes it |
| `agentd.feed.slot.lost` | 1, or absent from every replica for 5 minutes | the slot is invalidated (`wal_status = 'lost'`) and the feed has a gap: follow `history.md` ("After a lost slot"). A slot that does not exist yet, on a new deployment, is no gap only if nothing committed before Debezium Server first made it. Absent: no replica can read the slot |
| `webhook_deliveries` rows with `dropped_at` set | any for an enabled endpoint | `attempt` 3: the endpoint refused three attempts; check its URL and that the receiver holds a current secret (`agentd webhook-endpoints secrets list`). `attempt` below 3: the endpoint was disabled, deleted or of another organization when an attempt was due, and the sender's `INFO` or `ERROR` line names which |
| `agentd.retention.last_success` | older than 15 minutes while retention is set | retention stopped: read its `warn` lines |
| `agentd.scheduler.fires.due` (max across replicas) | above 0 for 5 minutes | due fires wait: the workers are failing or behind; read the `fires:` log lines and `agentd.scheduler.fires` with outcome `retried` |
| `agentd.scheduler.fire.lag` p99 | over 60 s | fires start late: check the database's load and the fire handlers' `warn` lines |
| `agentd.scheduler.fires` with outcome `session_failed` | any | the scheduler started the run, and its session could not be created: the `WARN` line `fires: a fire could not create its session` names the deployment, and `GET /v1/deployment_runs?deployment_id=<id>&has_error=true` gives the error |
| `agentd.scheduler.fires` with outcome `skipped` or `dropped` | any | the scheduler did not run an occurrence: `skipped` ran out of time before its following occurrence, either waiting for a worker or retrying after errors (its `retried` count and `WARN` lines show which); `dropped` has no handler or an unreadable spec (its `ERROR` line names the target) |

### A refused internal address

The `resource` field of the `WARN` line names what the URL belongs to. The key (`apikey_…`) that set the URL is the
`actor` of that row's insert: every write stamps the live row's `actor` with its own key (`history.md`), so a later
write, such as an archive or a token refresh, replaces it there. agentd keeps no history; the insert is on the change
feed, in the topic `agentd.public.<table>`, as an event with `op` `c` and the row's `actor`.
For `webhook` there is no key: the actor is `operator` (below).

- `mcp_call`, `resource` `session <sesn> agent <agent> v<version> server <name>`: the session's own copy of the
  agent (`doc->'agent'->'mcp_servers'` of its row) is what the loop connects to, and a session's create or update can
  replace those servers. First compare that copy with the agent version's servers. If the session's server of that
  name has a URL the version does not, a session write set it: read the session's insert and updates in
  `agentd.public.sessions` and take the first event whose row `doc` has the refused URL under `agent.mcp_servers`; its
  `actor` is the key.

  Otherwise the version set it. An agent version's servers never change after it is created, but a new version
  copies the servers it does not change, so its creator may not be the key that set the URL. Find the version that
  started the current run of versions whose server of that name has the refused URL:

  ```sql
  WITH v AS (
    SELECT version, actor, archived_at,
           EXISTS (SELECT 1 FROM jsonb_array_elements(a.doc->'mcp_servers') s
                   WHERE s->>'name' = '<name>' AND s->>'url' = '<url>') AS has
    FROM agents a
    WHERE workspace_id = '<workspace>' AND agent_id = '<agent>' AND version <= <version>)
  SELECT version, actor, archived_at FROM v
  WHERE has AND version > COALESCE((SELECT max(version) FROM v WHERE NOT has), 0)
  ORDER BY version LIMIT 1;
  ```

  Its `actor` set the URL, unless `archived_at` is set: then `actor` is the archiver, so read that version's insert
  from `agentd.public.agents`. Without the URL at hand, list the versions' `doc->'mcp_servers'` and find where its
  current value starts.
- `token_refresh`, `resource` `credential <vcrd> in vault <vlt>`: `token_endpoint` cannot change after the credential
  is created (VA-4), and every refresh claim stamps the live row, so read the credential's insert from
  `agentd.public.credentials`.
- `mcp_validate`: `api_key` is the key that asked for the check. The credential's events in
  `agentd.public.credentials` show which key set its `mcp_server_url`.
- `webhook`: `resource` names the endpoint. Endpoints are made only by `agentd webhook-endpoints`, whose writes carry
  the actor `operator`, not an API key: find who ran it in the audit records of the job or host that runs the
  command (`enable`, `disable` and secret changes also write `operator`, so the live row says nothing more). A URL cannot
  change after the endpoint is made, and making it checks the URL's text, not what its host resolves to. So a
  refused endpoint's host resolves to an internal address now: it may have from the start, or its DNS changed since.
