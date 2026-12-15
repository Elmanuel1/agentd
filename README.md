# agentd

agentd is a self-hosted server for Anthropic's Managed Agents API (`anthropic-beta: managed-agents-2026-04-01`).
It serves the same HTTP API as Anthropic, so an Anthropic SDK or the `ant` CLI works against it by changing
only the base URL and the API key. It runs the agent loop itself and calls the model through the Anthropic
Messages API or an OpenAI-compatible API such as OpenRouter.

## Quickstart

You need Docker with Compose, `openssl`, and an Anthropic or OpenRouter API key.

1. Set the stack's secrets and a model key, then start it:

   ```sh
   export POSTGRES_PASSWORD=$(openssl rand -hex 16)
   for v in AGENTD_API_KEY_PEPPERS AGENTD_WORK_TOKEN_KEYS AGENTD_SECRET_KEYS; do
     export "$v=k1:$(openssl rand -hex 32)"; done
   export AGENTD_ANTHROPIC_API_KEY=sk-ant-...   # or AGENTD_OPENROUTER_API_KEY
   docker compose -f docker/docker-compose.yml up -d
   ```

   The stack runs agentd on `http://127.0.0.1:8080` with Postgres, Kafka, Valkey and LocalStack (an AWS
   emulator for S3 and the secret stores). Every port is bound to `127.0.0.1`.

2. Read the API key the stack made for you. It is printed once, on each start:

   ```sh
   docker compose -f docker/docker-compose.yml logs keys
   ```

3. Point an Anthropic SDK at agentd and create an agent:

   ```python
   import os

   import anthropic

   client = anthropic.Anthropic(api_key=os.environ["AGENTD_API_KEY"], base_url="http://127.0.0.1:8080")
   agent = client.beta.agents.create(name="hello", model="claude-opus-5-5")
   print(agent.id)
   ```

From here, follow Anthropic's Managed Agents documentation: environments, sessions and their events work the
same way. A session's tools run on a worker that polls its environment (`ant beta:worker poll`), outside the
stack.

## What it serves

| Resource | Served |
|---|---|
| Agents, environments, vaults and credentials, files, skills | Yes |
| Sessions, their events and event streams (SSE) | Yes |
| Memory stores (`/v1/memory_stores`), with immutable versions | Yes |
| Deployments and their scheduled runs | Yes |
| Organizations and workspaces (Admin API, admin keys only) | Yes |
| Dreams | No: built, but no route is served |

agentd follows what the live API does where Anthropic's documentation differs from it. The cases found so far
are listed in [docs/architecture.md](docs/architecture.md#where-it-differs-from-the-documentation).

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

agentd is a Rust workspace. Building needs `protoc` and OpenSSL's headers; the tests are hermetic by default,
with Postgres, AWS, Temporal and TLS suites turned on by environment variables. See
[docs/development.md](docs/development.md).
