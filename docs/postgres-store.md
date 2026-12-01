# PostgreSQL persistence (store-postgres) — the default

Chosen because agentd is **dashboard-first**. Everything a UI needs —
list, filter, sort, search, paginate, count — is plain SQL, with no second
search copy to build or keep in sync. Records live in Postgres and blobs in
object storage. Each scheduled occurrence is a row of `fire_claims`, the fire
queue, written once with `INSERT … ON CONFLICT` in the transaction that moves
its schedule on; workers claim due rows with `FOR UPDATE SKIP LOCKED` under a
2-minute lease and retry a failed fire with backoff until its following
occurrence is due. Event streams read the log itself: each
replica tails every session it streams, woken by a Valkey signal
(`AGENTD_VALKEY_URL`) or a fallback timer (5 s plus up to 1 s of jitter), so a
stream on any replica sees every event. A new stream gets 529
`overloaded_error` while the primary is overloaded: a pool checkout waited over
1 s in the last 10 s, or its client connections, counted every 10 s, pass 90%
of `max_connections`. Streams already open keep streaming.

## Versions (Flyway-compatible)

| Component | Version | Note |
|---|---|---|
| PostgreSQL | **16** | Flyway 11 supports 9.5→latest; 16 is the safe LTS-grade pick |
| Flyway | **11** (11.20.3 tested) | manages `migrations/V*.sql`; 12.x also works |
| sqlx | 0.8 | runtime queries (no compile-time DB needed) |

## Schema — hybrid (queryable columns + `jsonb doc`)

Each table keeps the exact wire object in a `doc jsonb` column (perfect
fidelity, no lossy mapping) **and** lifts the fields a dashboard touches into
real, indexed columns:

```sql
create table agents (
  workspace_id text, agent_id text, version bigint,
  name text, archived_at timestamptz, created_at timestamptz,
  doc jsonb, primary key (workspace_id, agent_id, version));
create index agents_ws_created_idx on agents (workspace_id, created_at desc);
create index agents_ws_name_idx    on agents (workspace_id, name);
```

Dashboard queries are then trivial:

| Dashboard need | SQL |
|---|---|
| list latest of each agent | `select distinct on (agent_id) doc … order by agent_id, version desc` |
| newest first | indexed `order by created_at desc` |
| only active deployments | `where status = 'active'` (indexed) |
| failed runs only | `where has_error = true` |
| count tile | `select count(*) …` (indexed) |

## Migrations are Flyway-managed

The crate **never creates tables** — it only uses the migrated schema, so
schema changes go through reviewed `V*.sql` migrations (the tosspaper
convention). Apply them with real Flyway:

```sh
docker run --rm --network host \
  -v "$PWD/crates/adapters/store-postgres/migrations:/flyway/sql" \
  flyway/flyway:11-alpine \
  -url=jdbc:postgresql://localhost:5432/agentd -user=agentd -password=agentd \
  -locations=filesystem:/flyway/sql -postgresql.transactional.lock=false migrate
```

`-postgresql.transactional.lock=false` is required. By default Flyway holds its
lock inside an open transaction on a second connection, and `CREATE INDEX
CONCURRENTLY` waits for every open transaction to end, so the migration would
wait on Flyway itself forever.

`docker compose up` does this automatically (the `flyway` service runs
`migrate` and exits; `agentd` waits for it via
`service_completed_successfully`).

## The controller's session pair view

`controller_session_pairs (session_id, workspace_id, environment_id)` (V36) is a view over `sessions`, with
`environment_id` taken from `doc->>'environment_id'`. The egress proxy controller reads one session's pair by its
session id, served by the index `sessions_session_id_idx` on `sessions (session_id)` (V35). A deployment grants the
controller's read-only role `SELECT` on the view and nothing on `sessions`. agentd never reads the view.

## Run the integration tests

Hermetic `cargo test` skips them; against a live migrated DB:

```sh
AGENTD_PG_TESTS=1 DATABASE_URL=postgres://agentd:agentd@localhost:5432/agentd \
  cargo test -p store-postgres --test pg_integration
```

`pg_tls` connects with each `sslmode` to a Postgres that serves TLS on
`localhost:5433` (`docker/postgres/start-tls.sh`), and to the plain one at
`DATABASE_URL`:

```sh
docker/postgres/start-tls.sh /tmp/agentd-tls
AGENTD_PG_TLS_CA=/tmp/agentd-tls/ca.pem DATABASE_URL=postgres://agentd:agentd@localhost:5432/agentd \
  cargo test -p store-postgres --test pg_tls
```

`dashboard_queries_are_native_sql` proves the list/filter/count value. In
`pg_fire_queue`, `an_enqueued_occurrence_is_claimed_once_across_two_workers`
races two claims of one fire and asserts exactly one gets it, and
`a_worker_whose_lease_was_taken_over_cannot_finish_or_retry_the_fire` moves a
claim past its lease to prove the takeover and the claim token.

## Coverage

Implemented + tested against live Postgres: **agents** (versioned, `DISTINCT
ON` list), **deployments** (+ runs), **fire claims**, **files** (metadata in Postgres,
bytes in object storage through the `BlobStore` port
(`shared::ports::blobs`), which `blobs-s3` implements, never in the DB). Remaining entities reuse the same hybrid pattern — one module + a
`V2__*.sql` (or extend `V1`) each.
