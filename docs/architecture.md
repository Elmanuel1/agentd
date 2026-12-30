# Architecture

agentd is a Rust workspace. A request passes through the `api` crate, which checks the API key and the beta
header and writes Anthropic's response and error envelopes, to the crate of the resource it names.

```
SDK / ant CLI -> api (auth, beta gate, envelopes)
   |- crates/resources (one crate per resource):
   |    agents, environments, vaults (+ credentials), memory (+ versions)
   |    user-profiles (the end users of an application)
   |    files, skills, sessions (+ events, SSE), deployments (+ runs), dreams (+ runs)
   |    api-keys (workspace and environment keys), organizations (Admin API: me, workspaces; admin keys only)
   |    webhooks (deliveries to each organization's endpoints)
   |- shared           ids, limits (exact strings), error envelope, cron and DST engine, ports
   |- engine           the agent loop: one model call per step, rebuilt from the event log
   |- conformance      the fixture diff that checks agentd against the live API
```

## Ports

A port is a swappable backend interface: a trait agentd holds as `Arc<dyn Port>`, so a deployment picks its
backend from configuration at boot (`Backends::from_config`):

| Port | Backends |
|---|---|
| `SchedulerPort` | Postgres, or Temporal Schedules; every backend writes its occurrences to the fire queue, the Postgres table of scheduled occurrences that workers claim |
| `ModelClient` | The Anthropic Messages API, or an OpenAI-compatible API, chosen by model id |
| `BlobStore` | S3 |
| `SecretStore` | Postgres, sealed under `AGENTD_SECRET_KEYS`; or AWS Secrets Manager or SSM Parameter Store, under a KMS key (`AGENTD_SECRETS`) |
| `KeySource` | Postgres, which holds the API, admin and environment keys the `agentd` CLI makes |
| `ModelBudget` | Valkey, or no limit when none is configured |
| Change feed | Kafka, fed by Debezium, or Valkey Streams when `AGENTD_KAFKA_BROKERS` is unset |
| Storage, one trait per entity | Postgres |

A port with a native twin, such as `BlobStore` and `NativeBlobStore` (`shared::ports::blobs`), is implemented
through the twin. A backend writes plain `async fn` methods that return `Send` futures, and the blanket
`impl<T: NativeBlobStore> BlobStore for T` boxes each call (`shared::ports::BoxFuture`), so the backend is still
held as `Arc<dyn BlobStore>`.

A resource crate contributes a `Module`: its routes and the `FireHandler`s for its scheduled work.
`AppState::build` assembles every resource's module except dreams, so the dreams routes are not served and its
fire handler is not registered.

## Memory versions and dreams

A memory version is immutable, and a store's `latest` ref points at one of them, so a rollback moves the ref and
copies nothing. A dream proposes candidate versions; a review gate scores each on evidence, conflict and novelty,
and only a candidate that passes becomes a version. The next session that resolves `latest` reads the promoted
version. Dreams are not served.

## Where it differs from the documentation

Every wire shape, limit and error string was captured from the live Anthropic API (the fixtures in
`conformance/fixtures/`, captured 2026-07-03) and is checked by the `conformance` crate. Where the documentation
differs, agentd follows the live API:

1. A memory update is `POST`; `PATCH` and `PUT` answer `405` with `Allow: DELETE, GET, HEAD, POST`.
2. Session ids start with `sesn_`, not `session_`.
3. A malformed id answers `400` `Invalid agent ID.`, not `404`.
4. Environment names are not unique: a second create with the same name answers `200`.
5. A session's `metadata` has no entry limit; an agent's has 16.
6. `DELETE /v1/environments/{id}` answers `200`, not `204`.

One thing goes past the live API: a session create reads the `anthropic-user-profile-id` header, which live reads on
model requests only. agentd makes the session's model calls itself, so the session is where it learns the person.

## Code rules

The workspace enforces these at compile time:

- `unsafe_code = forbid`.
- Clippy denies `unwrap_used`, `expect_used`, `panic`, `indexing_slicing`, `todo`, `unimplemented` and
  `dbg_macro` in all code outside tests, and `missing_debug_implementations` warns.
- Ids are typed (`Id<Agent>` and `Id<Session>` are different types), event and status enums are matched
  exhaustively, and inputs are validated newtypes.
- `SecretString` has no `Serialize` impl, so writing a secret into a response or a log is a compile error.
