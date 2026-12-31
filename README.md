# agentd

agentd is a self-hosted server for Anthropic's Managed Agents API (`anthropic-beta: managed-agents-2026-04-01`).
It serves the same HTTP API as Anthropic, so an Anthropic SDK or the `ant` CLI works against it by changing
only the base URL and the API key. It runs the agent loop itself and calls the model through the Anthropic
Messages API or an OpenAI-compatible API such as OpenRouter.

## Quickstart

You need Git, Docker with Compose v2.20 or later, Python 3, and an Anthropic or OpenRouter API key.

1. Clone the repository and copy the example settings:

   ```sh
   git clone https://github.com/Elmanuel1/agentd.git && cd agentd
   cp docker/.env.example docker/.env
   ```

   Open `docker/.env` and set `AGENTD_ANTHROPIC_API_KEY`. For OpenRouter, set `AGENTD_OPENROUTER_API_KEY`;
   agents then name OpenRouter's ids after `openrouter/`, such as `openrouter/anthropic/claude-opus-5.5`
   (OpenRouter's ids write versions with dots).

2. Start the stack:

   ```sh
   docker compose -f docker/docker-compose.yml up -d
   ```

   The first start builds agentd's image from source, which takes several minutes. The stack runs agentd on
   `http://127.0.0.1:8080` with Postgres, Kafka, Debezium (which copies Postgres changes into Kafka), Valkey and
   LocalStack (an AWS emulator for S3 and the secret stores). Every port it publishes is bound to `127.0.0.1`.

3. Wait for the stack to make your API key, then export it:

   ```sh
   docker compose -f docker/docker-compose.yml wait keys &&
   export AGENTD_API_KEY=$(docker compose -f docker/docker-compose.yml logs --no-log-prefix keys | grep '^sk-ant-api03-' | tail -1)
   ```

   agentd makes API keys only through its CLI, so a one-off `keys` container makes one on each start and
   revokes the previous one. Read it again after a restart.

4. Point an Anthropic SDK at agentd and create an agent:

   ```sh
   pip install anthropic
   ```

   ```python
   import os

   import anthropic

   client = anthropic.Anthropic(api_key=os.environ["AGENTD_API_KEY"], base_url="http://127.0.0.1:8080")
   agent = client.beta.agents.create(name="hello", model="claude-opus-5-5")  # or an openrouter/ id
   print(agent.id)
   ```

From here, follow Anthropic's Managed Agents documentation: environments, sessions and their events work the
same way. A session's tools run on a worker that polls its environment (`ant beta:worker poll`), outside the
stack. A worker authenticates with an environment key, which the `agentd` CLI in the stack makes
([configuration](docs/configuration.md)):

```sh
docker compose -f docker/docker-compose.yml exec agentd \
  agentd environment-keys create --org org_dev --workspace wrkspc_01dev --environment <env_id>
```

## What it serves

| Resource | Served |
|---|---|
| Agents, environments, vaults and credentials, files, skills | Yes |
| User profiles (`/v1/user_profiles`), one per end user, named to the model provider on their sessions | Yes |
| Sessions, their events and event streams (server-sent events) | Yes |
| Environment work: the routes a worker polls, acknowledges and heartbeats | Yes |
| Memory stores (`/v1/memory_stores`), with immutable versions | Yes |
| Deployments and their scheduled runs | Yes |
| Organizations and workspaces (Admin API, admin keys only) | Yes |
| API keys | Through the `agentd` CLI, not the API |
| Webhooks | Sent to the endpoints made with `agentd webhook-endpoints`, not configured through the API |
| Dreams (background runs that propose new memory versions) | No: built, but no route is served |

agentd follows what the live API does where Anthropic's documentation differs from it. The cases are listed
in [docs/architecture.md](docs/architecture.md#where-it-differs-from-the-documentation).

## Documentation

| Page | Covers |
|---|---|
| [Configuration](docs/configuration.md) | Every setting, the backends for each port, and the `agentd` CLI |
| [Kubernetes](docs/kubernetes.md) | The Helm chart, scheduling, network policy and production settings |
| [Operations](docs/operations.md) | The process roles, a deployment, and the signals to watch |
| [Observability](docs/observability.md) | Traces, metrics and logs |
| [Releases](docs/releases.md) | Deploying a release and cutting one |
| [Postgres store](docs/postgres-store.md) | The default persistence |
| [Change records](docs/history.md) | The change feed from Postgres to Kafka |
| [Architecture](docs/architecture.md) | The crates, the swappable ports, and the code rules |
| [Development](docs/development.md) | Building, testing, and the TLS tests |

## Development

agentd is a Rust workspace at version 0.1.0. Building needs `protoc` and OpenSSL's headers; the tests are
hermetic by default, with Postgres, AWS, Temporal and TLS suites turned on by environment variables. See
[docs/development.md](docs/development.md). Changes come in as pull requests.

## License

None is granted: `Cargo.toml` declares the workspace `UNLICENSED`.
