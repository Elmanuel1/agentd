# Configuration

The binary reads its configuration from the environment once, at boot
(`api::Config::from_lookup`). Nothing else in agentd reads the environment,
except the OpenTelemetry SDK, which reads the standard `OTEL_*` variables.
Every port gets one backend, chosen by a selector variable; an unknown value
stops the boot with an error naming the variable. No setting turns a security
property off: there is no development mode, and a test gets what it needs from
fakes in test code, never from configuration ([Security](#security)).

## Backends

| Port | Selector | Values (default first) |
|---|---|---|
| Record store | `AGENTD_STORE` | `postgres` |
| Blob store | `AGENTD_BLOBS` | `s3` |
| Secret store | `AGENTD_SECRETS` | `postgres`: sealed in Postgres under the master keys `AGENTD_SECRET_KEYS`; `aws_sm`: one AWS Secrets Manager secret per credential; `aws_ssm`: one SSM Parameter Store parameter per credential, both under a customer-managed KMS key. Unset, `aws_sm` when `AGENTD_SECRETS_KMS_KEY_ID` is set, else `postgres` (see [Vault credentials](#vault-credentials)) |

## Settings

| Variable | Default | Meaning |
|---|---|---|
| `AGENTD_ADDR` | `0.0.0.0:8080` | Listen address |
| `DATABASE_URL` | required | Postgres connection, as a URL (`postgres://…`) or libpq's `key=value` string, with libpq's `sslmode` and `sslrootcert` (see [Encryption and authentication](#encryption-and-authentication)) |
| `AGENTD_PG_AUTH` | `password` | How each Postgres connection logs in: `password`, the password in `DATABASE_URL` and `AGENTD_PG_READ_URL`; `aws_iam`, an RDS IAM token for each new connection |
| `AGENTD_PG_READ_URL` | unset (the primary) | A Postgres read replica the events list (`GET /v1/sessions/{id}/events` and a thread's events) reads; every write, stream and other read uses `DATABASE_URL`. A list may lag the primary by the replica's delay |
| `AGENTD_VALKEY_URL` | required | The Valkey (or Redis) that holds the sessions' live streams ("Live streams" in the change feed section), so a stream on one replica sees events written on another; that carries the signals between replicas on the `agentd:sessions` pub/sub channel; and that the change streams are read from without Kafka; `rediss://` for TLS |
| `AGENTD_VALKEY_CA_CERT` | unset (the operating system's roots) | With a `rediss://` `AGENTD_VALKEY_URL`: the PEM file the server's certificate chains to |
| `AGENTD_KAFKA_BROKERS` | unset | Kafka's brokers (`host:port,…`), from whose topics agentd reads the change feed; unset, it reads it from Valkey Streams on `AGENTD_VALKEY_URL` |
| `AGENTD_KAFKA_SECURITY_PROTOCOL` | unset (`plaintext`) | librdkafka's `security.protocol`: `plaintext`, `ssl`, `sasl_plaintext` or `sasl_ssl` |
| `AGENTD_KAFKA_SASL_MECHANISM` | unset | librdkafka's `sasl.mechanism`: `PLAIN`, `SCRAM-SHA-256` or `SCRAM-SHA-512` |
| `AGENTD_KAFKA_SASL_USERNAME` | unset | librdkafka's `sasl.username` |
| `AGENTD_KAFKA_SASL_PASSWORD` | unset | librdkafka's `sasl.password`; the configuration's `Debug` hides it |
| `AGENTD_KAFKA_SSL_CA_LOCATION` | unset (the operating system's roots) | librdkafka's `ssl.ca.location`: the PEM file the brokers' certificates chain to |
| `AGENTD_KAFKA_AUTH` | `password` | `password`: the SASL settings above, if any; `aws_iam`: Amazon MSK IAM, over `SASL_SSL` with `OAUTHBEARER` tokens, with no `AGENTD_KAFKA_SASL_*` setting and no other `AGENTD_KAFKA_SECURITY_PROTOCOL` |
| `AGENTD_VALKEY_CLUSTER` | `false` | `true` when `AGENTD_VALKEY_URL` is a cluster's configuration endpoint (cluster mode enabled): agentd then follows the cluster's slots and subscribes over RESP3 |
| `AGENTD_CHANGES_PREFIX` | `agentd` | Debezium's `topic.prefix`: agentd reads the change feed's tables from `<prefix>.public.<table>`, the delete messages from `<prefix>.message` and an external scheduler's fires from `<prefix>.fires` |
| `AGENTD_CHANGES_SLOT` | `agentd_changes` | Debezium's replication slot, which every replica reads every 10 s into the `agentd.feed.slot.*` gauges (`docs/history.md`) |
| `AGENTD_EVENT_RETENTION_DAYS` | unset (events kept) | Archived sessions lose their events this many days after archiving. Every 5 minutes one replica deletes them, walking an hour back from the cutoff (a process's first run walks from the oldest); `agentd.retention.last_success` records each run |
| `AGENTD_DB_POOL_SIZE` | `10` | Postgres connections per replica |
| `AGENTD_DB_POOL_WAIT_MS` | `5000` | Longest wait for a free connection, and for opening or recycling one; past it the request fails instead of queueing |
| `AGENTD_BLOB_BUCKET` | `agentd-artifacts` | The bucket every blob lives in. It belongs to one agentd database and holds only its blobs: the cleanup sweep removes an object no row names, and it lists the bucket (`s3:ListBucket`) |
| `AGENTD_S3_REGION` | `AWS_REGION`, `AWS_DEFAULT_REGION` or the profile's, else `us-east-1` | Bucket region |
| `AGENTD_AWS_ENDPOINT` | unset (AWS S3) | Custom S3 endpoint (MinIO, LocalStack): `https://` to any host, or `http://` only to a loopback address, `localhost` or a single-label container name |
| `AGENTD_S3_PATH_STYLE` | `1` with a custom endpoint, else `0` | Path-style bucket addressing |
| `AGENTD_S3_ROLE_ARN` | unset | Role to assume with the default-chain credentials |
| `AGENTD_S3_CREATE_BUCKET` | `0` | Create the bucket at boot when it is missing |
| `AGENTD_S3_LOCATION_CONSTRAINT` | the region on AWS S3 (none in `us-east-1`); none with a custom endpoint | The location constraint a created bucket gets, for an S3-compatible store that names locations its own way |
| `AGENTD_API_KEY_PEPPERS` | required | `<id>:<hex>,…`: the peppers every API key digest is keyed with (see [Keys from the environment](#keys-from-the-environment)) |
| `AGENTD_WORK_TOKEN_KEYS` | required | `<id>:<hex>,…`: the first signs work tokens, every one verifies them |
| `AGENTD_PROXY_URL_TEMPLATE` | `http://proxy-{environment}.ws-{workspace}:8080` | A `cloud` work secret's `HTTPS_PROXY` (set only when the session has a credential), the egress proxy of the session's workspace and environment; it must name both `{workspace}` and `{environment}` (see [Work](#work)) |
| `AGENTD_RUNTIME_KEYS` | unset (no runtime key) | agentd's runtime keys, `sk-ant-oat01-…`, comma separated, the current one first |
| `AGENTD_ANTHROPIC_API_KEY` | unset (no Anthropic models) | The loop's key for the Messages API |
| `AGENTD_OPENROUTER_API_KEY` | unset (no OpenAI-compatible models) | The loop's key for the API at `AGENTD_MODEL_BASE_URL` |
| `AGENTD_WEBHOOK_ENDPOINT_CACHE_SECONDS` | `300` | How long a replica holds a webhook endpoint and its opened secrets after reading them from Postgres; at most 10,000 are held (see [Webhooks](#webhooks)) |
| `RUST_LOG` | `info` | Log level |


## The loop

Every session runs on agentd's own loop. The step queue (`loop_steps`) holds
one row per session and per thread with work, each claimed under its own
lease, so a session's threads call the model at the same time on any replica.
- **The session's own step.** A client event, or a worker's
  `user.tool_result`, wakes it in the same commit. It takes the client's
  events, starts each thread with work (the running status and each thread's
  running event, then a step for that thread), and makes the decisions that
  span the threads: an interrupt stops every thread, a grading round starts
  once the primary thread has replied and no delegate is mid-turn, the session
  idles when no thread works, and its usage is the sum of every thread's
  calls. It calls no model.
- **A thread's step.** It reads its own thread's events and the session-wide
  events, not the other threads' work. It builds one model call's prompt from
  them and commits the call's start before the call, then the reply's events
  after it, then wakes the session's step.

Each thread is a stream of the log (`session_events.thread_id`), and its
latest compaction checkpoint is the snapshot it resumes from: a step reads a
thread's events from the event the checkpoint covers through, never the
events before it. The session-wide events are read whole: every `session.*`
event, the outcomes' evaluation spans and the client events that answer no
call (`user.message`, `user.interrupt`, `user.tool_confirmation`,
`user.define_outcome`, `system.message`), and a thread's step reads the
answers to its calls by the call they answer. The session's own step reads each thread this way; a thread's
step reads only its own. A grader that compacted reads its round whole, so
its count of replies with no grade spans the round. Usage, cost and the
budget are sums the database computes over every `span.model_request_end`,
every thread's.

The session's own step builds no prompt, so it reads no processed tool
result's content. A thread's step reads every result whole: its prompt
carries each one, capped, until the thread compacts. The stored events stay
whole.

A worker claims steps while its replica's memory is under
`AGENTD_MEMORY_TARGET`, with no count of steps: the working set of its
container (cgroup usage less the page cache it can drop) over its limit, or
the host's share in use where the container has no limit. At the target it
claims nothing more until memory falls, but always runs one step; past half
the target it claims one step per 50 ms, so a burst of claims cannot outrun
what their reads add. Replicas scale on memory and on `agentd.loop.steps_due`.

Steps take no session-wide lock. Readers serve each event only once every
older transaction has finished, and page by (transaction, number), so the
events list never skips an event that commits after a later-numbered one.

A claim's lease is `AGENTD_LOOP_LEASE_SECONDS` (30 s). While a step runs, its
worker renews the lease every third of its length, so slow MCP or model work
never outlasts it; a step whose claim is gone (another
worker took it, or the session was deleted) stops where it is and sends
nothing more. Nothing is held in a replica between steps. A step cut off by a
crash or an evicted replica renews nothing, so another worker runs it again
from the log once its lease runs out, within 30 s by default. A
`user.interrupt` sent during a
call cancels it. Built-in tool calls are parked for the session's worker,
which takes the session's work item:
- a `self_hosted` session idles `requires_action` until its worker posts
  `user.tool_result`;
- a `cloud` session stays `running`, and its worker's results show as
  `agent.tool_result`.

An agent, and the grader, is offered the toolset's `bash`, `read`, `write`, `edit`, `glob` and `grep`.
`web_fetch` and `web_search` are not offered: on live they are server tools, which agentd does not run yet, and
no worker runs them.
The system prompt is the agent's own, then its skills, each with its name, its description and where its
`SKILL.md` sits (`/workspace/skills/<name>/SKILL.md`); the grader's lists the agent's skills too. A skill that
cannot be read is left out.

A roster thread's or the grader's built-in calls show on the session's stream
with their `session_thread_id`, so the official worker runs them from it, and
its results land on the call's thread. A coordinator has live's three roster
tools, with live's descriptions: `create_agent` (`agent_name`, `task`) opens a
roster thread that runs beside the coordinator and returns its `thread_id`;
`send_to_agent` (`thread_id`, `message`) sends that thread a follow-up; and
`list_agents` lists the threads started, each with its status, and the agents
on the roster. A delegate's reply reaches the coordinator as a message tagged
`<agent-notification>` whose header carries the thread's id. An outcome is
graded on the grader's own thread, in a round that starts when the primary
thread ends a turn with no roster thread still working, and not after a turn
an interrupt ended. The agent is told to
work on the outcome on its own until the result is delivered, deciding by its
instructions where the task is unclear, and gets each round's findings back.

The loop calls the model itself, with one key per provider from the
environment: `AGENTD_ANTHROPIC_API_KEY` and `AGENTD_OPENROUTER_API_KEY`. A
model id with a `/` goes to the
OpenAI-compatible API at `AGENTD_MODEL_BASE_URL` (default
`https://openrouter.ai/api/v1`), and any other id to the
Messages API at `AGENTD_ANTHROPIC_BASE_URL`. A Messages API call asks for
thinking: adaptive, or a budget of a quarter of the output cap for
`claude-haiku-4-5`, `claude-sonnet-4-5` and `claude-opus-4-5`. Each call that
reasons writes `agent.thinking` (no content, as live), and its signed thinking
blocks are kept beside that event, never served, and sent back unmodified in
the call that follows. With `AGENTD_THINKING_DISPLAY=summarized`, an adaptive
call also asks for `display: "summarized"`, and `agent.thinking` carries the
call's readable thinking as `content`, a paragraph per block; the API returns a
summary, never the raw reasoning, and a call whose thinking has no readable text
still writes the event with no content. The same setting serves an
OpenAI-compatible reply's readable reasoning (`message.reasoning`, or the
summary and text entries of `message.reasoning_details`) as that `content`; it
is never sent back to a model. The system prompt and the tool
list carry prompt-cache marks. A call that fails with 408, 409, 429 or 5xx is
retried with backoff and jitter, never sooner than `retry-after`, within the
step's 10 minute deadline.

| Variable | Default | Meaning |
|---|---|---|
| `AGENTD_ROLE` | `all` | `api` serves the API and runs no loop worker; `loop` runs loop workers only and serves no route (each answers `404`); `all` does both. Retention runs in `api` and `all`; every role runs the fire workers, the change feed's handlers, and the built-in tick or the Temporal worker (`AGENTD_SCHEDULER`) |
| `AGENTD_SCHEDULER` | `postgres` | The scheduler sink: `postgres`, the built-in scheduler whose tick every replica runs, or `temporal`, Temporal Schedules (see Scheduled work) |
| `AGENTD_TEMPORAL_ADDRESS` | `http://localhost:7233` | With `temporal`: the Temporal frontend; `https://` reaches it over TLS |
| `AGENTD_TEMPORAL_API_KEY` | unset | With an `https://` address: the API key (Temporal Cloud's) every call carries as a bearer token |
| `AGENTD_TEMPORAL_TLS_SERVER_CA_CERT_PATH` | unset (the operating system's roots) | With an `https://` address: the PEM file the frontend's certificate chains to |
| `AGENTD_TEMPORAL_NAMESPACE` | `default` | With `temporal`: the namespace that holds agentd's schedules |
| `AGENTD_TEMPORAL_TASK_QUEUE` | `agentd` | With `temporal`: the task queue agentd's Temporal worker polls |
| `AGENTD_MEMORY_TARGET` | `0.8` | The share of the replica's memory limit, above 0 and at most 1, below which its loop claims steps |
| `AGENTD_MODEL_CONCURRENCY_PER_WORKSPACE` | `32` | Steps of one workspace held at once |
| `AGENTD_LOOP_LEASE_SECONDS` | `30` | A claimed step's lease, renewed every third of it while the step runs; a step whose replica stops is taken over after it |
| `AGENTD_MODEL_ATTEMPTS` | `5` | Tries per model call |
| `AGENTD_MAX_OUTPUT_TOKENS` | unset: `16000`, or the model's own maximum when lower | The output cap per model call, never above the model's own maximum. Model calls are not streamed, so the default stays below the length an unstreamed response can reach before an HTTP timeout |
| `AGENTD_MAX_CONTINUATIONS` | `8` | Calls a turn may make to continue a response cut off at the output cap (`stop_reason: max_tokens`). The cut-off response stays in the conversation, followed by a user turn asking the model to continue; a tool call it cut off does not run. Past this many in one turn, the turn stops with a `session.error` and `retries_exhausted` |
| `AGENTD_THINKING_DISPLAY` | `omitted` | `omitted` serves `agent.thinking` with no content, as live; `summarized` asks each call for a summary of its thinking and serves it as the event's `content`, as it does an OpenAI-compatible reply's reasoning |
| `AGENTD_MODEL_RPM`, `AGENTD_MODEL_ITPM` | unset (no limit) | Requests and input tokens per provider and minute, shared by every replica in Valkey (`AGENTD_VALKEY_URL`); a step over it waits for the next minute. Without Valkey there is no limit |
| `AGENTD_MODELS` | unset | Model ids agents may name beyond the built-in Anthropic ones, comma-separated |
| `AGENTD_ANTHROPIC_BASE_URL` | `https://api.anthropic.com` | The Messages API the loop calls |
| `AGENTD_MODEL_BASE_URL` | `https://openrouter.ai/api/v1` | The OpenAI-compatible API the loop calls for a model id with a `/` |
| `AGENTD_MODEL_PRICES_URL` | `https://openrouter.ai/api/v1/models` | The model list Anthropic's list prices are read from, at start and once a day; empty, the built-in table alone |
| `AGENTD_TOOL_OUTPUT_TOKEN_LIMIT` | `16000` | The most of one tool result a prompt carries; the stored event stays whole |

Each model's context window and output maximum come from its provider's model
list, read once per process: the Messages API's `GET /v1/models/{id}`
(`max_input_tokens`, `max_tokens`) and the OpenAI-compatible list's
`context_length` and `top_provider.max_completion_tokens`. A model its provider does not
list fails its step as a model error. The loop estimates a thread's prompt from
its last call's tokens and a token per 4 bytes since. Every tool result is
capped at `AGENTD_TOOL_OUTPUT_TOKEN_LIMIT`; no result is cleared from a
prompt, so each call's prompt extends the last one and the provider's prompt
cache holds. Past 80% of the window, and when no tool call is waiting, the step runs a compaction call
instead of the turn, with the turn's system prompt and tools: on-demand
compaction (`compact-2026-09-04`) for an Anthropic model, a handoff prompt for
any other. It summarises from the thread's latest checkpoint, keeps the last
two calls verbatim and quotes the user's messages newest first. Its
`agent.thread_context_compacted` event is the thread's checkpoint; the summary
is kept beside it and never served. Every later call starts with the signed
block, sent back unmodified, or with the summary. A compaction that returns
no summary lets the turn run on the whole prompt.

### Who a call is for

Model providers block abuse by the name a call gives its end user. agentd sends that name as `user` to an
OpenAI-compatible provider and as `metadata.user_id` to the Messages API. Bedrock is sent none.

The name is a SHA-256 hash of the workspace and a person or a session, so the call carries neither id. Set
`user_id` in a session's `metadata` to your own id for the person, and all their sessions share one name. Use an
opaque id, not an email address: a hash of a guessable id can be found by guessing. A session without `user_id` has
a name of its own, and so has each run a deployment starts, whatever the deployment's `metadata`. The provider's
usage reports group calls by this name.

### MCP servers

The loop connects to an agent's MCP servers itself, over streamable HTTP, and
never from a worker. Each step reads the session's environment, its stored
connections (`mcp_connections`) and its vault credentials once, and connects
only a server that needs it: at the start of each turn, with no stored
connection, after its credential changed, or when the server answers 404 to the
stored `Mcp-Session-Id`. A server is reached only at a public address: a URL
that resolves to a loopback, private or link-local address, or a host the
environment's `limited` networking does not allow, is not called. A server that
cannot be reached gets `mcp_connection_failed_error` (a refused credential,
`mcp_authentication_failed_error`) before the turn's model call; the turn goes
on without its tools, and the next turn tries again. The credential is the
first of the session's vaults' `mcp_oauth` or `static_bearer` credentials
keyed by the server's URL; with none the connection is unauthenticated. A
request the server answers 401 to a credential is sent once more with no
`Authorization` header. Each request waits up to 125 s for its answer
(`mcp_oauth_validate`'s probe, 30 s). A call that fails gets an `is_error`
`agent.mcp_tool_result` and no `session.error`, and the server stays usable for
the turn's next call: `upstream server error (HTTP <code>)` for an error
status, `upstream server error (HTTP 502)` for a call left unanswered or
unreached, and `MCP server '<name>' authentication failed: …` when the server
refuses a `static_bearer` credential. A step's calls run one after another,
and each call's `agent.mcp_tool_result`, after its `session.error` when it has
one, is written as soon as the call finishes, before the next call goes out.
The last result lands in the step's commit, which keeps the session due, so the
next step calls the model with the results. A step run again after a crash or
a failed write calls only the tools still unanswered, so at most the call in
flight is sent again; a write that finds the claim gone stops the step before
its next call. An
expired `mcp_oauth` token is refreshed by one worker, claimed on the
credential's row; a worker that finds the row updated less than 30 s ago keeps
the results of the calls that ran and runs the step again a second later. An
allowed call is committed with its step and
called by the next one, with no model call in between; an asked one idles the
session `requires_action`. A deployment's fire whose agent names an MCP host
its environment blocks creates no session: its run records
`mcp_egress_blocked_error` and the deployment pauses.

A session's list cost adds each model call's cost at list price. A
Messages API call is priced as the model that served it, at Anthropic's
[list prices](https://platform.claude.com/docs/en/about-claude/pricing) for
input, 5-minute cache writes, cache reads and output, with a model's higher
rates for a long prompt. Each replica reads the prices from the model list at
`AGENTD_MODEL_PRICES_URL` (OpenRouter's public list, whose `anthropic/`
entries carry Anthropic's rates) at start and once a day. A read that
fails keeps the prices last read. To read new prices sooner, restart the
replicas, for example `kubectl rollout restart deployment/<api>
deployment/<loop>` for the API and loop deployments. A model the list lacks, and every model
before the first read, takes the built-in table, which has Claude Haiku 5.5's
higher rates for a prompt over 100,000 tokens. An OpenAI-compatible call
takes the cost its provider reports. The budget is checked before each call
against the exact cost so far, and `usage.list_cost` reports it rounded to
the nearest cent. A session whose exact cost has reached its budget, or that
ran a model with no list price, stops its turn with `budget_reached` before
its next call. A budgeted session cannot be created when its agent, or a
roster agent or advisor of it, names a Messages API model with no list
price (an `AGENTD_MODELS` extra): the create is a 400 that names the model.

## S3 credentials

S3 credentials always come from the AWS default chain: `AWS_ACCESS_KEY_ID` and
`AWS_SECRET_ACCESS_KEY`, a profile (including SSO and `credential_process`),
web identity, the ECS task role or the EC2 instance role. This holds with or without `AGENTD_AWS_ENDPOINT`. With
`AGENTD_S3_ROLE_ARN`, those credentials assume the role and S3 is called as it.

## Vault credentials

Each credential's secret material goes to the secret store `AGENTD_SECRETS`
names: `postgres`, `aws_sm` or `aws_ssm`, the names iron-proxy gives the same
sources. `aws` also selects the Secrets Manager store. Unset (or blank), it
is `aws_sm` when `AGENTD_SECRETS_KMS_KEY_ID` is set and `postgres` otherwise,
so an existing AWS deployment keeps its store with no change. Every store keeps one secret
per credential, keyed by its workspace, vault and credential ids, each checked
against the id charset before any call, so no input reaches a secret in
another workspace. Archiving a credential deletes its secret. Archiving a
vault archives its credentials, and deleting one deletes them, in one
transaction under the vault's row lock; their secrets are deleted right after
the commit. A create or rotation writes its secret first and takes it back
out when the vault or credential turns out archived or gone, so no archived
credential keeps a secret. Reads are not cached.

Our `cloud` runtime swaps `environment_variable` values in at egress from
Secrets Manager or Parameter Store, never from Postgres, so a deployment that
runs that swap uses `aws_sm` or `aws_ssm`. With `AGENTD_SECRETS` resolved to
`postgres` and `AGENTD_RUNTIME_KEYS` set, agentd logs one `WARN` at boot
saying that `environment_variable` credentials in cloud sessions are not
swapped; it still starts, since each environment, not the configuration, says
whether it is `cloud`.

### Postgres

With `AGENTD_SECRETS=postgres`, each secret is one row of `vault_secrets`:
each write seals the value with AES-256-GCM under a single-use key that
HKDF-SHA256 derives from the first master key and a fresh 32-byte salt. The
value is bound to the workspace, vault, credential and kind, so a row copied to
another credential, or with its kind changed, does not open. The row keeps the
salt, names the master key's id and records when it was last written
(`written_at`, which the cleanup sweep reads); the master keys themselves are
only in `AGENTD_SECRET_KEYS`, never in the database, a log or an error. A put,
a read and a delete are one statement each, on the primary. A row that does
not open (its key left the ring, or the row was altered) is an error, logged
at `ERROR`. The table is not on the change feed.

| Variable | Default | Meaning |
|---|---|---|
| `AGENTD_SECRET_KEYS` | required | `<id>:<hex>,…`: the master keys, each exactly 32 bytes (64 hex digits, `openssl rand -hex 32`). The first seals every new write; every one opens what it sealed. A bad entry is named by its position, never its text |

Keep the master keys apart from the database and its backups: whoever holds
both reads every credential. To rotate a master key:

1. Add the new key second in `AGENTD_SECRET_KEYS` on every replica: every
   replica can open what it will seal.
2. Move it first on every replica: new writes use it.
3. Run `agentd vault-secrets reseal`. It seals every row not under the first
   key again under the first key with a new salt, 500 rows a page, and
   prints how many it moved and each row still under another key, by its ids
   and key id. It does the same for the webhook endpoints' signing secrets
   (see [Webhooks](#webhooks)), whichever store keeps the vault secrets. A write between its read and its write of a row wins. It exits
   with failure while any row remains; run it again once every replica has
   the new key first.
4. Drop the old key.

After a suspected master key leak, rotate as above, and have tenants rotate
their own credentials: a copy of the database may already be out. Value keys
need no rotation, since every write derives a new one.

### Secrets Manager

With `AGENTD_SECRETS=aws_sm`, each secret is one Secrets Manager secret,
`<prefix>/<workspace>/<vault>/<credential>`, created under the configured KMS
key and tagged `workspace`, `vault`, `managed-by=agentd` and `workspace_ns`,
the namespace of the workspace's proxies (`ws-` and the workspace id named as
in [Work](#work), `ws-wrkspc-01abc-5bca32d3`), which their IAM role compares
with the pod's `kubernetes-namespace` session tag. A write creates
the secret, or puts a new value when it exists, with one
`ClientRequestToken`, so a retry never adds a second version. A secret deleted
inside its recovery window is restored and written again; a delete keeps the
recovery window. A write that puts a value into an existing or restored secret
then adds the create's tags with one `TagResource`, since Secrets Manager tags
only at create. An `environment_variable` credential's secret is also tagged
`credential_type=environment_variable` when it is created, so that a sandbox
worker's egress swap (`agentd-worker`) is granted those secrets and no others;
`agentd vault-secrets tag` gives the ones created before every tag a created
secret carries, `workspace_ns` among them (1 Postgres read, then one
`TagResource` each; tagging one twice changes nothing). Run it once after every
agentd replica runs a version that writes `workspace_ns`, so that no secret an
older replica creates is left without it.

### SSM Parameter Store

With `AGENTD_SECRETS=aws_ssm`, each secret is one SecureString parameter,
`/<prefix>/<workspace>/<vault>/<credential>`, encrypted under the configured
KMS key, in the Intelligent-Tiering tier, tagged as Secrets Manager secrets
are. A write creates the parameter with its tags, or, when it exists,
overwrites its value with the same type, key and tier and then adds the
create's tags with one `AddTagsToResource` (1 `PutParameter` call, or 2 and
the tagging call). SSM takes tags only on a create, and a delete between the
refused create and the overwrite makes the overwrite a create, so every
overwrite is tagged; when tagging fails, the write returns the error with the
new value kept, and a retry tags it again. A read is one `GetParameter` with
decryption; a delete is one `DeleteParameter`, and a missing parameter is
already deleted. A parameter has no recovery window, so
`AGENTD_SECRETS_RECOVERY_DAYS` is refused. SSM reserves names starting `aws` or `ssm` in any letter case and
allows 15 levels, so the prefix may not start so and has at most 12 segments.
`agentd vault-secrets tag` and `reseal` change nothing on this store.

Parameter Store's limits, as AWS states them:
- `GetParameter` is 40 calls a second per account and region by default,
  10,000 with higher throughput turned on (billed per call). The loop reads up
  to one secret per MCP server per step, about 2,000 a second at 10,000
  sessions, so a busy deployment needs higher throughput. agentd does not
  change the account setting.
- `PutParameter` is 3 calls a second by default and 10 with higher throughput.
  An OAuth refresh overwrites, two calls (and one `AddTagsToResource`), once
  an hour per credential: about 3,000 refreshed credentials by default and
  10,000 with higher throughput, with headroom.
- A value is at most 8 KB (an advanced parameter; Intelligent-Tiering makes a
  parameter advanced only when it needs to be). A larger credential fails its
  write with an error naming the parameter.
- A parameter keeps its 100 most recent versions until it is deleted.

### Settings for the AWS stores

| Variable | Default | Meaning |
|---|---|---|
| `AGENTD_SECRETS_KMS_KEY_ID` | required for `aws_sm` and `aws_ssm` | The customer-managed KMS key: key id, key ARN, alias name or alias ARN. At boot `kms:DescribeKey` must show it reachable, customer managed, enabled and symmetric, or agentd does not start. An AWS managed key (`aws/secretsmanager`, `aws/ssm`) is refused |
| `AGENTD_SECRETS_PREFIX` | `agentd` | The first segments of every name: `/`-separated segments of ASCII letters, digits and `_`, at most 128 characters. It belongs to one agentd database: the cleanup sweep removes a secret under it that no credential names |
| `AGENTD_SECRETS_REGION` | `AWS_REGION`, `AWS_DEFAULT_REGION` or the profile's, else `us-east-1` | Region |
| `AGENTD_SECRETS_ENDPOINT` | unset (AWS) | Custom endpoint for Secrets Manager or SSM, and KMS (LocalStack), under the same rule as `AGENTD_AWS_ENDPOINT` |
| `AGENTD_SECRETS_ROLE_ARN` | unset | Role to assume with the default-chain credentials |
| `AGENTD_SECRETS_RECOVERY_DAYS` | `7` | `aws_sm` only: days a deleted secret stays recoverable, 7 to 30 |
| `AGENTD_SECRETS_ATTEMPT_TIMEOUT_MS` | `5000` | The longest one attempt of a secret store or KMS call waits; at most `AGENTD_SECRETS_OPERATION_TIMEOUT_MS` |
| `AGENTD_SECRETS_OPERATION_TIMEOUT_MS` | `15000` | The longest a secret store or KMS call takes, its retries included; past it the request it serves fails instead of waiting |

Credentials come from the AWS default chain, as for S3. The least-privilege
IAM policies for agentd, the key and the workers are in
[`deploy/iam`](../deploy/iam/README.md).

Secret values cross the secret store port as `secrecy::SecretString`, whose
`Debug` is redacted and whose memory is zeroed on drop. Errors name the secret
and the AWS error code, never a value or an AWS message. The AWS SDK's
`debug` and `trace` events, which can print request and response bodies, are
dropped from every log whatever `RUST_LOG` says.

## Keys from the environment

agentd reads its own keys from environment variables; how the deployment fills
them (a secrets manager, a task definition) is the deployment's concern. Each
key ring is `<id>:<hex>,…`, ids of letters and digits, keys of at least 16
bytes (32 exactly for `AGENTD_SECRET_KEYS`, under [Postgres](#postgres)):

| Variable | What it is |
|---|---|
| `AGENTD_API_KEY_PEPPERS` | The peppers every API key digest is keyed with. The first keys each new digest. A request's key is looked up under every pepper in one query, and a key found under an older one is stored under the first from then on, so a pepper rotates by putting a new one first and dropping the old one once no key is stored under it |
| `AGENTD_WORK_TOKEN_KEYS` | Signs work tokens, `agentd-wt-<key id>.<claims>.<mac>`. A token verifies while its key id is in the ring |
| `AGENTD_RUNTIME_KEYS` | agentd's runtime keys, the current one first. The poller of `cloud` environments polls the runtime queue with the first; every one listed reaches it, so a key rotates by putting the new one first and dropping the old one once no poller uses it. Make one with `printf 'sk-ant-oat01-%sAA' "$(openssl rand 64 \| base64 \| tr '+/' '-_' \| tr -d '=\n')"` |
| `AGENTD_ANTHROPIC_API_KEY`, `AGENTD_OPENROUTER_API_KEY` | The model providers' keys |

Every replica must have the same rings. The secret store holds only tenant
vault credentials.

## Work

Each session has one work item, its id the session's, in the Postgres
`work_items` table, reused for every run. An item waits on a queue: a
`self_hosted` environment's own (its environment id), or the runtime queue
(`runtime`) for `cloud` sessions; it is queued when the session is created.
A worker's poller
polls `GET /v1/environments/{queue}/work/poll` with its environment key and
gets the oldest queued item not handed out in the last `reclaim_older_than_ms`
(default 5000), with its work secret; the item is handed out again if no one
acknowledges it in that time. A heartbeat with no `desired_ttl_seconds`, or 0,
grants a 300 s lease; any other integer is granted and echoed as given. An
item with no heartbeats stays `active`; a `stopping` item whose lease runs out
is served as `stopped`. Archiving or deleting a session stops its item
(`stopping` while a worker holds it) and keeps it. `AGENTD_API_BASE_URL`
(required) is agentd's API as workers reach it, the work secret's
`api_base_url`.

The work secret is base64url JSON with live's nine keys in live's order:
`version` (1), `session_ingress_token` (`""`), `api_base_url`, `sources` and
`auth` (`[]`), `sessions_token` (the item's work token), `claude_code_args`
(`{}`), `environment_variables` and `use_code_sessions` (`true`). For a
`cloud` session, `environment_variables` maps the `secret_name` of each
unarchived `environment_variable` credential in its vaults (the first vault in
`vault_ids` wins a name) to its placeholder, `agentd-ph-<credential id>`, never
the value, and, when it lists any, sets `HTTPS_PROXY` to the egress proxy of
the session's workspace and environment, over any credential of that name. The
proxy swaps a placeholder for the value on the credential's allowed hosts. A
session with no such credential has no placeholder to swap, so it gets no
`HTTPS_PROXY` and its tools reach the network as the sandbox's own policy lets
them. `HTTPS_PROXY` comes
from `AGENTD_PROXY_URL_TEMPLATE`, whose `{workspace}` and `{environment}` are
each filled with its id lowercased, `_` turned into `-`, then `-` and the
first 8 hex digits of the SHA-256 of the raw id (`wrkspc_01AbC` is
`wrkspc-01abc-5bca32d3`), the names the proxy's Kubernetes Service and
namespace carry. For a `self_hosted` session `environment_variables` is `{}`.

A work token reaches its own item (read, ack, heartbeat, stop), its own
session (read, events, stream, and `POST …/events` with `user.tool_result`
and `user.custom_tool_result` for the session's unanswered calls only), the
files its session mounts (read and download, though no API key can download
an upload), the outputs it saves (`POST /v1/files`, scoped to its session and
downloadable, whatever `scope_id` says; it lists its own session's files only,
each output with the `path` its upload gave, and deletes only its outputs), its agents'
skills, and the memory stores its session attaches (a write to one attached
`read_only` is a 403). Anything else does not exist for it. Every token
request reads its item, and a token whose item is `stopped` is a 401.

## API keys

There are three kinds of key, told apart by prefix, and the route decides
which one a request needs: `/v1/organizations` routes take admin keys only,
every other route workspace keys and environment keys, and the work tokens
described under [Work](#work). Every key is 86 base64url characters from 64
random bytes after its prefix, then `AA`. Only an HMAC-SHA256 digest of a key is kept,
keyed with the current pepper of `AGENTD_API_KEY_PEPPERS`, so the stored
digests alone verify nothing. With 512 bits of entropy a key cannot be guessed, so a slow password
hash such as argon2id would only add cost to every request. Nothing is
cached, so a revoke holds from the next request.

- **Organizations** are rows of the Postgres `organizations` table, made by
  `agentd organization create`, which prints the id given with `--id` or a
  generated `org_…` one. Every workspace, environment, key and work item names
  an existing organization: a key create for an unknown one fails and names it.
  `agentd organization delete` removes an organization that owns nothing: no
  workspace, environment, key (revoked ones included), work item or webhook
  endpoint names it.
  Otherwise it deletes nothing, names a table that still names the
  organization, and exits with failure. Keys are revoked, never deleted, and workspaces are
  archived, so an organization that has had a key or a workspace stays.
- **Workspace keys** (`sk-ant-api03-…`, `apikey_…`) act for one org and one
  workspace. Each is a row in the Postgres `api_keys` table: its digest under
  a unique index, its id, org, workspace, name, partial key hint, and the time
  it was created and revoked. A request computes its key's digest and reads
  the unrevoked row stored under one of its digests.
- **Environment keys** (`sk-ant-oat01-…`, `envkey_…`) are a worker's poller's
  Bearer token, as live issues them in its Console: each acts for one org,
  workspace and `self_hosted` environment, and is a row in the Postgres
  `environment_keys` table, its digest under a unique index. As on live, one
  sent as `x-api-key` is a 401 `invalid x-api-key`; it reaches its
  environment's work list, poll, stats, ack, heartbeat and stop, and the
  reads, events and stream of its environment's sessions (any other
  session is a 404); every other route is live's 403 `permission_error`
  ("OAuth token does not meet scope requirement …"). A workspace key on
  `work/poll` is a 401 `Invalid bearer token`. agentd's own runtime keys
  (`AGENTD_RUNTIME_KEYS`) reach the runtime queue's routes the same
  way, across workspaces, and also `GET /v1/environments/{id}` for an
  environment with a work item on the runtime queue, so a launcher can apply
  its networking; any other environment is the same 403.
- **Admin keys** (`sk-ant-admin01-…`, `adminkey_…`) act for one org. Each is a
  row in the Postgres `admin_keys` table, its digest under a unique index, with
  its id, org, name, partial key hint, and the time it was created and revoked.

```bash
agentd organization create [--id <org_id>]                                    # prints the new org id, on stdout
agentd organization delete <org_id>                                           # removes an org that owns nothing
agentd keys create --org <org_id> --workspace <workspace_id> [--name <name>]   # prints the key once, on stdout
agentd keys list                                                              # id, org, workspace, status, hint, created, name
agentd keys revoke <apikey_id>
agentd admin-keys create --org <org_id> [--name <name>]                       # prints the key once, on stdout
agentd admin-keys list                                                        # id, org, status, hint, created, name
agentd admin-keys revoke <adminkey_id>
agentd environment-keys create --org <org_id> --workspace <workspace_id> --environment <env_id> [--name <name>]   # prints the key once
agentd environment-keys list                                                  # id, org, workspace, environment, status, hint, created, name
agentd environment-keys revoke <envkey_id>
agentd vault-secrets tag                                                      # tags existing environment_variable secrets
agentd vault-secrets reseal                                                   # moves Postgres secrets to the first master key
```

The commands read the same configuration as the server, so `DATABASE_URL` is
required for all of them when `AGENTD_STORE` is unset or `postgres`, and so
is `AGENTD_API_KEY_PEPPERS`. `agentd keys`, `agentd admin-keys` and `agentd
environment-keys` use Postgres (migrated); `agentd vault-secrets tag` reads the
credentials from Postgres and tags their secrets in Secrets Manager, and
`agentd vault-secrets reseal` re-seals the Postgres store's rows
([Postgres](#postgres)); each does nothing on a store that needs neither. A key is
printed once and never stored; lose it and create another.

## Encryption and authentication

Each backing service is set on its own, in the way that service names it, so one deployment can mix them (Postgres
on IAM, Kafka with a password, Valkey plain). Every service has the same three modes:

| Mode | For |
|---|---|
| Plain, no TLS | Local development and CI: what every service gets when nothing is set |
| TLS with a password or key | A server's certificate is checked against the CA file when one is set, else against the operating system's roots (the image's `ca-certificates`; `SSL_CERT_FILE` names another bundle) |
| IAM | AWS only: a token minted from the AWS default credential chain (environment keys, web identity, ECS task or EC2 instance role) instead of a password, always over TLS |

| Service | Plain | TLS | IAM |
|---|---|---|---|
| Postgres | `sslmode=disable`, or `prefer` (the default) to a server without TLS | `sslmode=verify-full` with `sslrootcert=<file>` (or `system`) | `AGENTD_PG_AUTH=aws_iam` |
| Kafka | the default | `AGENTD_KAFKA_SECURITY_PROTOCOL=sasl_ssl` (or `ssl`), the `AGENTD_KAFKA_SASL_*` settings, `AGENTD_KAFKA_SSL_CA_LOCATION` | `AGENTD_KAFKA_AUTH=aws_iam` |
| Valkey | `redis://` | `rediss://user:password@host`, `AGENTD_VALKEY_CA_CERT` | none |
| Temporal | `http://` | `https://`, `AGENTD_TEMPORAL_API_KEY`, `AGENTD_TEMPORAL_TLS_SERVER_CA_CERT_PATH` | none |
| OTLP collector | `http://` | `https://`, `OTEL_EXPORTER_OTLP_CERTIFICATE`, a header in `OTEL_EXPORTER_OTLP_HEADERS` | none |
| S3, Secrets Manager, KMS | none | always `https://` (see `AGENTD_AWS_ENDPOINT`) | the AWS default credential chain |

Postgres's `sslmode` is libpq's (<https://www.postgresql.org/docs/current/libpq-ssl.html>): `prefer` uses TLS
when the server offers it and `require` insists on it, neither checking the certificate; `verify-ca` checks its
chain and `verify-full` its chain and host name. `require` with an `sslrootcert` checks the chain, as libpq does.
`allow` is not supported. The commands (`agentd keys`, `agentd vault-secrets`) connect the same way.

With `AGENTD_PG_AUTH=aws_iam`, each new connection's password is an RDS IAM token for its host, port and the user
in the URL, signed in the AWS region of the default chain (`AWS_REGION`); `DATABASE_URL` needs no password, and its
`sslmode` must be `require`, `verify-ca` or `verify-full`, and it names a single host, or agentd stops at boot. The database user needs the
`rds_iam` role and the AWS principal `rds-db:connect` on it.

With `AGENTD_KAFKA_AUTH=aws_iam`, agentd reads over `SASL_SSL` with `OAUTHBEARER`, each token an Amazon MSK IAM
token for the region of the default chain, which librdkafka asks for again before the last one expires (15
minutes). The principal needs `kafka-cluster:Connect` and the read permissions on the change topics and the
`agentd.*` consumer groups.

A setting that only TLS uses (a CA file, the Temporal API key) with a plain address stops the boot with an error
naming it.

## Security

There is no switch that weakens any of these; each is the only behaviour.

- Vault credentials are sealed: in Postgres under a single-use key per write,
  derived from master keys held only in the environment, or in Secrets Manager or Parameter
  Store under a customer-managed KMS key. There is no plain store.
- API keys are peppered digests in Postgres, made by `agentd keys`, `agentd
  environment-keys` and `agentd admin-keys`. No API key is read from the
  environment and there is no default key; only agentd's own runtime keys are.
- agentd runs no tool and starts no container: a session's tools run on the
  worker that polls its environment, which holds only the work token of the
  item it took.
- An AWS endpoint override is `https://`, or plain `http://` only to the
  machine itself or a single-label container name, as an emulator runs on.
  Such a name must resolve on the private network (a Compose or Kubernetes
  service), never through a DNS search domain to another host.
- `DATABASE_URL` has no default, and the configuration's `Debug` shows it
  without its password, as it shows `AGENTD_KAFKA_SASL_PASSWORD` and
  `AGENTD_TEMPORAL_API_KEY` only as set.
- A minted IAM token is only sent over a connection that must be encrypted,
  and the Temporal API key only over `https://`.
- agentd serves plain HTTP. Put it behind a TLS-terminating load balancer or
  ingress, keep the listener on a private network, and never expose port 8080
  to the internet: API keys travel in request headers.
- There is no CORS layer, so browsers cannot call agentd across origins, and
  there is no debug or admin endpoint. Every route needs an API key.
- A `cloud` work secret carries a placeholder for each `environment_variable`
  credential, never its value.
- The dev and observability stacks require their passwords, publish their
  ports on `127.0.0.1` (OTLP ingest aside), and run Grafana without
  anonymous access.

## Scheduled work

A resource that owns scheduled work (deployments) registers a fire handler
for its kind. The dreams module is not assembled, so no dream handler is
registered. Each fire runs through the handler of its target's kind, under
the tenant that registered the schedule.

Schedules go through an outbox. Each change (a deployment's create, pause,
unpause or archive) is written to `schedule_outbox` in the transaction of the
deployment write that causes it, and removed in the same transaction, so the
table stays empty and the change lives on in the WAL. Debezium Server reads
the WAL into `agentd.public.schedule_outbox` of the change feed (below), and
one replica at a time applies the changes in order to the scheduler sink. A
change the sink cannot apply because it is unavailable holds the stream until
it applies; a change the sink refuses as invalid, or one that does not
decode, is logged at `ERROR` and passed over. Deployment create refuses a
schedule with no occurrence in the next year, as live does.

The built-in sink is the Postgres scheduler: one `schedules` row per target.
Every replica claims due rows every 10 s with `FOR UPDATE SKIP LOCKED`, in
batches of 100 until a batch comes back short, and in each batch's
transaction writes each schedule's latest due occurrence to the fire queue,
`fire_claims`, and moves the schedule to its next time. Older missed
occurrences are dropped, so after downtime a schedule fires once and resumes,
with no backfill. A schedule whose spec cannot be read is paused and logged
at `ERROR`. Unpause moves a schedule to its next occurrence after the
unpause, so a time it missed while paused never fires. An external scheduler
delivers its fires to `agentd.fires` of the feed: on Kafka one record per
fire, its value `{"spec": …, "scheduled_at": …}`; on Valkey Streams one entry
per fire with the fields `spec` (the schedule's spec as JSON) and
`scheduled_at` (RFC 3339). Each is written to the fire queue the same way and
acknowledged once that write commits.

With `AGENTD_SCHEDULER=temporal` the sink is Temporal Schedules, and the
built-in tick does not run. Each schedule (id: the target, such as
`deployment/depl_…`) has the deployment's cron and timezone, no Temporal
jitter (the fire queue applies live's), overlap `AllowAll` and a catch-up
window of ten years, longer than any gap between a cron's occurrences, so
no missed occurrence falls outside the window; the fire queue skips one
delivered after its following occurrence, so after an outage each schedule's
latest missed occurrence runs and the older ones are skipped. Temporal
buffers a bounded number of missed actions per schedule and drops later
ones: 1,000 by default in the Temporal server's scheduler workflow, a
setting of the deployment's Temporal server and version. A schedule that misses
more than that in one Temporal outage, such as a per-minute cron down for
over 16 hours, loses its latest missed occurrence and fires again at its
next one. Check the target server's buffer setting before relying on
recovery from a long outage. Its action starts the workflow `FireWorkflow` on
`AGENTD_TEMPORAL_TASK_QUEUE`, which agentd's Temporal worker, on every
replica, runs: one activity writes the action's scheduled time, the
`TemporalScheduledStartTime` Temporal sets, to the fire queue, and Temporal
retries it until the write commits. agentd's fire workers run it from there.

The fire queue holds one row per occurrence, keyed by its workspace, target
and time, so a repeated delivery (a scheduler retry, a stream entry a stopped
replica left pending) finds the row it wrote. An occurrence is due after its
listed time by live's jitter: up to 15 percent of the interval to the
schedule's following occurrence, at least 5 s and at most 9 minutes, the same
for every delivery; `upcoming_runs_at` and the run's `scheduled_at` keep the
exact time. Every replica runs due fires every second, up to 16 at once, each
claimed under a 2-minute lease and run within 60 s. A fire that records a run,
with a session or with an error such as `session_rate_limited`, is done
(`outcome` `ran`) and never retried. Any other failure (the database, a
timeout, a replica stopped mid-fire) runs it again after a backoff from 2 s
doubling to 5 minutes, with jitter. A fire still not run when its schedule's
following occurrence is due is done with `outcome` `skipped` and logged at
`WARN`; one whose kind has no handler or whose spec cannot be read is done
with `outcome` `dropped` and logged at `ERROR`. A claim's attempt count is its
token: a worker whose lease another took over writes nothing and logs the
lost lease at `WARN`. A deployment fire derives its run and session ids from
the deployment and the fire time, so a fire run again finds the session and
run the first made and makes no second one. Two runs of one fire that overlap
queue the session's initial events once: the session's insert carries them,
so they land with the insert that lands and roll back with the one that fails
on the session's id. A fire that finds its session already made returns it
and queues nothing. Done rows are deleted every hour
30 days after their occurrence.

## The change feed

Debezium Server reads the committed changes of the tables in `docker/debezium/application.properties` (the
outboxes and the tracked tables of `docs/history.md`) from Postgres's WAL (pgoutput, the publication and slot
`agentd_changes`) and writes each table's to the topic `agentd.public.<table>` of the feed, and the tracked
tables' `agentd-history` delete messages to `agentd.message`. Its offsets are rows of `debezium_offsets` in the
same database, which it creates on first start. Every minute it writes a logical message to the WAL, so the slot
moves on while the captured tables are quiet, and a heartbeat record to `__debezium-heartbeat.agentd`, which agentd
does not read. The same properties
file runs in every deployment; the environment overrides any key in it
(`debezium.source.database.hostname` is `DEBEZIUM_SOURCE_DATABASE_HOSTNAME`).
Compose runs it as the `debezium` service; CI starts it with
`docker/debezium/start-ci.sh`.

The feed is Kafka when `AGENTD_KAFKA_BROKERS` is set, and Debezium runs with
its Kafka sink (the default). Each replica reads each topic in the consumer
group `agentd.<topic>` and commits a record's offset once its handler
succeeds; a record whose handler fails is retried in place, so nothing behind
it in its partition overtakes it. While it handles or retries a record, the
consumer keeps polling, so it stays in its group past `max.poll.interval.ms`,
and pauses and moves back any partition that delivers a record meanwhile, so
nothing behind the record is handled first. The group assigns partitions
`cooperative-sticky`: a join moves only the partitions balance needs, so a
one-partition topic stays with its holder, and a moved partition's attempt
ends uncommitted, for its next owner to read. A topic that does not exist yet,
a table with no change yet, is waited for on the same subscription: consumers
read the cluster's topics every 10 s, so its first record is read soon after
Debezium writes it. An ordered table's topic has one
partition, which the group gives to one replica at a time. An external scheduler writes
its fires to the topic `agentd.fires`, each record's value
`{"spec": …, "scheduled_at": "<RFC 3339>"}`. The topics' retention trims them.

Without Kafka, the feed is Valkey Streams on `AGENTD_VALKEY_URL`, and
Debezium runs with `DEBEZIUM_SINK_TYPE=redis`. Each replica reads each stream
in the consumer group `agentd`; an ordered stream is read by one replica at a
time under a lease in Valkey. Heartbeats go to the stream
`__debezium-heartbeat.agentd` (the sink stalls on a heartbeat it is told to
skip). An entry stays in its stream after it is acknowledged, so once a minute
each replica trims each stream it reads below the oldest entry a group still
needs (its oldest pending entry, else the last one it was delivered), and the
heartbeat stream to its last 100 entries. Compose and the CI test job run the
Kafka feed; the CI SDK job runs the Valkey Streams feed on a one-node Valkey
cluster.

In production:

- **Postgres** runs with `wal_level=logical` (on RDS and Aurora, the parameter
  `rds.logical_replication=1`, then a reboot) and `max_slot_wal_keep_size` sized as `docs/history.md` says
  ("WAL sizing"), so a stalled slot cannot fill the disk. A slot past that size is invalidated and the changes
  in it are lost to the feed's handlers.
- **Debezium's role** has `REPLICATION` (on RDS, `GRANT rds_replication`),
  `SELECT` on the captured tables, and `CREATE` on the schema for its offsets
  table. The publication is made once by the tables' owner,
  `CREATE PUBLICATION agentd_changes FOR TABLE` with the tables of `table.include.list`, and Debezium
  runs with `DEBEZIUM_SOURCE_PUBLICATION_AUTOCREATE_MODE=disabled`. A table
  added to the feed joins `table.include.list` and the publication
  (`ALTER PUBLICATION agentd_changes ADD TABLE …`).
- **The heartbeat table** `debezium_heartbeat` (`id smallint primary key, ts timestamptz not null`,
  `V34__debezium_heartbeat.sql`) holds one row for Debezium's heartbeat action query to upsert. On RDS, WAL that
  other databases on the instance write holds the slot while the captured tables are idle; a deployment there adds
  `debezium_heartbeat` to the publication, grants Debezium's role `INSERT` and `UPDATE` on it, and sets
  `DEBEZIUM_SOURCE_HEARTBEAT_ACTION_QUERY` to an upsert of that row, so the slot advances. agentd never reads or
  writes the table, and compose and CI leave it out of the publication.
- **Debezium Server** runs as exactly one instance (`quay.io/debezium/server`,
  the version compose pins), restarted when it stops; a second instance
  cannot take the slot. With the Redis sink in cluster mode it must be
  3.5.2 or later: earlier releases never close the pipeline a batch to one
  slot opens, so each such batch keeps a pooled connection, and once the pool
  is empty the sink stops writing without an error. Its connections come
  from the environment: `DEBEZIUM_SOURCE_DATABASE_HOSTNAME`, `_PORT`, `_DBNAME`, `_USER`,
  `_PASSWORD` and `_SSLMODE` (`require`); the offsets' JDBC URL, user and
  password in `DEBEZIUM_SOURCE_OFFSET_STORAGE_JDBC_CONNECTION_URL`, `_USER`
  and `_PASSWORD`; and the Kafka sink's
  `DEBEZIUM_SINK_KAFKA_PRODUCER_BOOTSTRAP_SERVERS`. It answers
  `GET /q/health` on port 8080.
- **Kafka** has the topics `agentd.public.<table>` for each table of `table.include.list`,
  `agentd.message` and `agentd.fires`
  made before Debezium starts, each with one partition (the session events' topic may have more, as
  "Live streams" says), replication factor 3
  and `min.insync.replicas=2`, so a record Debezium has written survives the
  loss of a broker. Retention is longer than the longest time every replica
  may be down; a record past it is gone before agentd reads it. agentd reaches
  the brokers at `AGENTD_KAFKA_BROKERS`.
- **Valkey** keeps nothing that must outlive it while the feed is on Kafka:
  the signals are delivered at most once and the budget's counters expire
  after two minutes. A standalone Valkey serves, or a cluster's configuration
  endpoint with `AGENTD_VALKEY_CLUSTER=true`; `rediss://` for TLS.
- **Valkey's connections** are a fixed set per agentd process, all opened at boot: one for each change stream it
  reads, which also carries that stream's claims, acknowledgements and lease (five on the Valkey Streams feed:
  the schedule outbox, the webhook deliveries, the session events, the sessions and the fires; four without
  `AGENTD_SECRET_KEYS`, which sends no webhook; none on Kafka), one that the short commands share (the signals
  it publishes, the live streams, the model budget and the stream trims), and two subscriptions (the signals
  channel and the live streams' channels). That is 8 connections per process on the Valkey Streams feed (7
  without `AGENTD_SECRET_KEYS`) and 3 on Kafka; on a cluster each of them reaches every primary. A trim opens no
  connection. A dropped connection is made again, with its subscriptions, without a restart. Size `maxclients`
  and any connection alarm from this count times the processes of every role.

The signals to alarm on, with their thresholds:

| Signal | Read from | Alarm when |
|---|---|---|
| Slot | `agentd.feed.slot.safe_wal`, `agentd.feed.slot.lost` and `agentd.feed.slot.retained_wal` (`docs/history.md`, "The slot") | safe WAL below 25% of `max_slot_wal_keep_size`, lost, or retained WAL growing for 15 minutes |
| Debezium health | `GET /q/health` | down for 2 minutes |
| Feed backlog | Kafka: the lag of the groups `agentd.agentd.public.<table>` and `agentd.agentd.message`; Valkey: `lag` and `pending` of the group `agentd` in `XINFO GROUPS agentd.public.<table>` and `XINFO GROUPS agentd.message` | above 0 for 10 minutes |

### Live streams

A session's stream (`GET /v1/sessions/{id}/events/stream`) reads no event from Postgres while it keeps up. The
change feed appends each `session_events` row that is inserted processed, and each stamp that processes a client
event, to the session's live stream in Valkey, in commit order per session. An archive appends an archived end,
a delete a deleted end. A live stream is the Valkey stream `agentd:live:{<workspace>:<session>}` and its hash
`agentd:live:{<workspace>:<session>}:meta` (its epoch and last entry number), with the sorted set
`agentd:live:{<workspace>:<session>}:known` of the items it stored (event ids, `archived`, `deleted`) by number.
An item already known keeps its number and is not stored again, so a change the feed delivers twice is stored
once, while the set still holds it: a repeat after 100 newer items of the session is stored again, and a
stream gets it again once the tail's 5 s of sent ids passed it. It keeps about the latest 100 entries and as
many known items, and expires 5 minutes after its last append; a new key starts a new epoch. Each append, a
known item's included, is pushed on the channel of the same name: `SPUBLISH` on a cluster, `PUBLISH` on a
standalone Valkey.

Each replica runs up to two tails per session it streams: one for streams opened before the session was
archived, which end on its archived end, and one for streams opened after, which ignore it. A tail subscribes
to the session's channel, reads the last entry number, and sends each entry after it to the session's streams
on that replica; a stream starts after the latest entry, with no replay. A skipped number or a resubscribe
reads the gap from the Valkey stream, except on a tail with no position yet (no key when it started, and no
entry since), which reads the gap from Postgres on a resubscribe, on the retry of any failed read, on a
catch-up after it fell behind, and for an entry that reaches it while a read is pending, since the epoch it
sees may not be its first. A gap the Valkey stream no longer holds, or a new epoch, reads the session's events
processed since 5 s before the last one sent (or before the stream opened) from Postgres, in pages of 1000, in
`processed_at` order, and sends the ones not sent: a tail keeps the ids it sent for the same 5 s. Such a gap
may hide the archived end, so a tail whose streams end on it reads the session, after the last entry number
and before the log, and ends them when the session is archived. Every tail reads the session after the last
entry number when it starts, so a delete committed while its first stream opened ends it, and so does an
archive where its streams end on it. Each replica stamps `processed_at` by its own clock, so the 5 s covers
clock skew between replicas, and a first fill may send events from up to 5 s before the stream opened. A
failed read of the Valkey stream or of Postgres is read again after 1 s, doubling up to 30 s, until it
succeeds or the session's last stream on the replica closes; an archived stream ends only after its last read
succeeds. On the archived end, a stream opened before the archive sends the events the log holds, then ends. A
deleted end sends `session.deleted` and ends the stream. While the feed is stalled, open streams send nothing;
once it moves, they send what they missed, from Valkey or from Postgres.

The feed reads `session_events` keyed by session (`message.key.columns`), so a session's records stay in one
partition, in commit order; on Kafka a large deployment can give the topic more than one partition, read in
parallel across replicas. A record carries a whole event as JSON text that the record escapes again, up to twice
the API's 32 MiB body, so the topic `agentd.public.session_events` takes records up to 72 MiB
(`max.message.bytes=75497472`, the brokers' `message.max.bytes` at least that; the properties file sets
Debezium's `max.request.size` and `buffer.memory` to the same), and a larger one stops Debezium and so the whole
feed. It
keeps records an hour (`retention.ms=3600000`): a stream opened later starts after the latest entry anyway.
Valkey holds, for each session with an event in the last 5 minutes, up to about 100 of its events: size its
memory for those sessions times 100 times the average event, with `maxmemory-policy noeviction`: an eviction policy
could also evict the feed's leases and the model budget's counters. A full Valkey refuses the feed's appends, and
the feed stalls until memory frees; alarm on `used_memory` above 80% of `maxmemory`.

## Webhooks

A webhook endpoint is a URL that receives an organization's events as signed HTTP posts. Each endpoint belongs to
one organization and has one to five signing secrets. Both live in Postgres; the `agentd webhook-endpoints` command
is the one way to make and change them.

Quickstart, run with the server's environment: the command reads the whole configuration, as the server does, and
uses `DATABASE_URL` and `AGENTD_SECRET_KEYS` from it:

```sh
agentd webhook-endpoints create --org org_01abc --url https://hooks.example.com/agentd
# stdout: the endpoint id (whep_…), then its first secret (whsec_…), shown this once
```

Give the receiver the secret; it verifies each post with Standard Webhooks. A replica reads an endpoint and opens its
secrets the first time a delivery needs it, then holds it for `AGENTD_WEBHOOK_ENDPOINT_CACHE_SECONDS` (5 minutes by
default) and reads it again after that. A replica holds at most 10,000 endpoints; past that the least used go first.
A change below lets every replica's copy of the endpoint go when it commits: each replica listens on the Postgres
channel `agentd_webhook_endpoints`, which triggers on the endpoint tables notify. A notification sent while a
replica's listening connection is down is lost; that replica lets every endpoint go once it is back, and until then
the time an endpoint is held bounds the change. A connection pooler in transaction mode does not pass `LISTEN`
on; there, changes take that long.

| Command | What it does |
|---|---|
| `create --org <org> --url <https url> [--id <id>]` | Makes an endpoint with a generated `whep_…` id, or the id given, and its first secret. Prints the id, then the secret |
| `list --org <org>` | One line per endpoint: id, URL, `enabled` or `disabled`, when it was made |
| `disable --org <org> <id>`, `enable --org <org> <id>` | A disabled endpoint gets no new event. Deliveries already queued for it, retries included, are dropped unsent |
| `delete --org <org> <id>` | Deletes the endpoint, its secrets and its deliveries, in one transaction. No replica sends to it after the commit |
| `secrets create --org <org> <id>` | Adds a secret, up to 5 (two creates at once cannot pass 5). Prints it this once. Posts carry its signature from the commit on |
| `secrets list --org <org> <id>` | One line per secret: its `whsk_…` id and when it was made. Never the value |
| `secrets delete --org <org> <id> <secret>` | Deletes a secret. The last one is refused, even when two deletes run at once: delete the endpoint instead |

Every command names the organization and reaches only its endpoints. The command and the services behind it are
the same ones an admin API would call.

To rotate a secret, add a new one and give it to the receiver, keeping the old one there too; once every replica
has reloaded, delete the old one; wait one more reload interval plus about two minutes, so every attempt signed
before the delete (retries run about 31 s apart, three attempts at most) has ended, then take it off the receiver. Each post carries one signature per secret in
`webhook-signature`, space-separated, and the receiver accepts a post when any signature verifies with a secret it
holds, so posts verify throughout.

A delivery is sent only to an endpoint of the organization its event belongs to. An endpoint id deleted and made
again for another organization while deliveries waited gets none of them: each is dropped and logged at `ERROR`.

A URL must be `https://`, and a name that is `localhost` or ends in `.localhost`, or a literal internal address, is
refused when the endpoint is made. A hostname is not resolved then: what it resolves to can change, so it is
checked on every attempt instead (below).

Each secret is sealed as a vault secret is under `AGENTD_SECRET_KEYS` (see [Postgres](#postgres)), bound to its
endpoint and secret ids, whatever `AGENTD_SECRETS` names. Without `AGENTD_SECRET_KEYS` no webhook is sent, and the
server logs that once at boot. Each replica holds the opened secrets in memory, as it holds the master keys; keep
core dumps off on agentd's hosts so neither reaches a disk. A secret that does not open is logged at `ERROR` and
left out; an endpoint with no secret that opens gets nothing.

`webhook_endpoints` and `webhook_endpoint_secrets` are on the change feed: each row records who wrote it
(`actor`: `operator` for the command), and each delete is announced.

### Events and delivery

agentd sends each organization's enabled endpoints live's webhook events: `session.status_run_started`,
`session.status_idled` and `session.status_terminated` when a session's status changes (an archive terminates the
session; a session created with `initial_events` starts `running`, and its `session.status_run_started` comes with
its first `session.status_running` event), the vault and credential lifecycle events (`vault.created`,
`vault.archived` with one `vault_credential.archived` for each credential it archives, `vault.deleted` with one
`vault_credential.deleted` for each of its credentials, archived ones included, `vault_credential.created`,
`vault_credential.archived`, `vault_credential.deleted`), and `vault_credential.refresh_failed`. Each delivery is a
`webhook_deliveries` row written in the commit of the change it reports, one per enabled endpoint of the
organization at that commit. The change feed hands each new row to the sender, which posts live's body
(`{"type": "event", "id": "whe_…", "created_at", "data": {…}}`) signed with Standard Webhooks (`webhook-id`,
`webhook-timestamp`, `webhook-signature`, keyed with each of the endpoint's `whsec_` secrets) and
`user-agent: Claude-Platform`. A delivery not answered 2xx is sent twice more, 31 s apart, each attempt signed anew
under the same `webhook-id`, then dropped; the row records `delivered_at` or `dropped_at`. Delivery is at least
once, so a receiver dedupes on `webhook-id`.

Each attempt posts to the endpoint's URL, within one 10 s deadline for the lookup and the request, and connects the
way agentd reaches an MCP server: a host that resolves to a private, loopback, link-local (the cloud metadata
address among them), shared (`100.64.0.0/10`), benchmarking, reserved, multicast or unspecified address, or an IPv6
address that embeds one, is refused before any byte is sent; the connection is pinned to the addresses just
checked; and a redirect is never followed. A refusal counts as a failed attempt, and counts in
`agentd.net.refused`. Put a receiver on an internal network behind a public hostname.

## Telemetry

| Variable | Default | Meaning |
|---|---|---|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | unset (no export) | OTLP gRPC endpoint for traces, metrics and logs, such as `http://localhost:4317`; `https://` exports over TLS. The OpenTelemetry SDK reads the other standard `OTEL_*` variables (`OTEL_METRIC_EXPORT_INTERVAL`, `OTEL_EXPORTER_OTLP_HEADERS`) itself |
| `OTEL_EXPORTER_OTLP_CERTIFICATE` | unset (the operating system's roots) | The PEM file an `https://` collector's certificate chains to; it needs every exporter's endpoint (`OTEL_EXPORTER_OTLP_<SIGNAL>_ENDPOINT`, else `OTEL_EXPORTER_OTLP_ENDPOINT`) to be TLS: `https://`, or no scheme without `OTEL_EXPORTER_OTLP_<SIGNAL>_INSECURE` or `OTEL_EXPORTER_OTLP_INSECURE` set to `true`, as the exporter reads them. An exporter with a plain or `unix:` endpoint gets no TLS |
| `AGENTD_LOG_FORMAT` | `text` | `json` writes one JSON object per log line to stdout |
| `RUST_LOG` | `info` | Log filter, `tracing-subscriber` syntax |

`docs/observability.md` lists every signal.

