# Development

## Building

Building needs two system packages besides a Rust toolchain:

- `protoc`, because the Temporal SDK compiles its protobuf definitions: `brew install protobuf`, or Debian's
  `protobuf-compiler` and `libprotobuf-dev`.
- OpenSSL's headers, because librdkafka is built with TLS against the system OpenSSL: `brew install openssl`, or
  Debian's `libssl-dev`.

## Tests

```sh
cargo test --workspace
```

The tests are hermetic by default. These variables turn on the suites that need a server:

| Variable | Turns on |
|---|---|
| `AGENTD_PG_TESTS=1` | The Postgres tests, against the migrated database `DATABASE_URL` names ([how](postgres-store.md#run-the-integration-tests)) |
| `AGENTD_AWS_ENDPOINT` | The S3, Secrets Manager, SSM and KMS tests, against that endpoint (LocalStack in the stack) |
| `AGENTD_TEMPORAL_ADDRESS` | The Temporal tests |
| `AGENTD_WEBHOOK_RECEIVER` | With `AGENTD_PG_TESTS=1`, the webhook delivery tests, against the receiver whose work dir it names ([how](#webhook-delivery-tests)) |

## What a change's tests cover

Start from the requirement IDs the change touches (`.specs/<initiative>/requirements.md`) and list, for each one:

- its happy path;
- each way it can fail: each dependency failing (down, timing out, answering an error), each state that stops it
  (disabled, deleted, another organization's), each limit (the cap, the last one left, none), and each race the code
  guards (two writes at once);
- the test that tries each case, by name.

A failure case asserts what was stored, as the happy path does (the row's end and its attempt count), not only the
error returned. A requirement whose only test is its happy path is not done, and the pull request names the tests
behind each requirement it marks as passing.

## Webhook delivery tests

`pg_webhook_delivery` makes endpoints as `agentd webhook-endpoints` does, hands each delivery row to the sender as
the change feed does, and posts it over TLS to `docker/webhook-receiver/receiver.py`. The receiver verifies each
signature and logs what it got. Each way a delivery ends is tried:

- delivered;
- delivered on a retry;
- dropped after three attempts: rejected, redirected, too slow or unreachable;
- refused at an internal address, with the refusal's warning;
- dropped with no attempt: disabled, deleted or another organization's.

The receiver is `webhook-receiver.test` on port 9443, with a certificate from the test CA:

```sh
echo '127.0.0.1 webhook-receiver.test' | sudo tee -a /etc/hosts
docker/tls/certs.sh /tmp/agentd-tls
mkdir -p /tmp/agentd-webhooks
python3 docker/webhook-receiver/receiver.py /tmp/agentd-tls /tmp/agentd-webhooks &
SSL_CERT_FILE=/tmp/agentd-tls/ca.pem AGENTD_PG_TESTS=1 AGENTD_WEBHOOK_RECEIVER=/tmp/agentd-webhooks \
  cargo test -p store-postgres --test pg_webhook_delivery
```

`SSL_CERT_FILE` makes the sender trust the test CA on Linux. Without it, every delivery fails its TLS check and is
dropped after three attempts. Set `NO_PROXY=webhook-receiver.test` too if an HTTPS proxy is set.

## TLS tests

The TLS tests run against servers whose certificates a test CA signed (`docker/tls/certs.sh`). Each is skipped
unless its CA path is set:

```sh
docker/postgres/start-tls.sh /tmp/agentd-tls   # Postgres with TLS on localhost:5433
docker/kafka/start-secure.sh /tmp/agentd-tls   # Kafka with SASL_SSL on localhost:19093, SSL on localhost:19094
docker/valkey/start-tls.sh /tmp/agentd-tls     # Valkey with TLS on localhost:6390
AGENTD_PG_TLS_CA=/tmp/agentd-tls/ca.pem AGENTD_KAFKA_TLS_CA=/tmp/agentd-tls/ca.pem \
  AGENTD_VALKEY_TLS_URL=rediss://localhost:6390 AGENTD_VALKEY_TLS_CA=/tmp/agentd-tls/ca.pem \
  AGENTD_TEMPORAL_TLS_CA=/tmp/agentd-tls/ca.pem AGENTD_OTLP_TLS_CA=/tmp/agentd-tls/ca.pem \
  cargo test --workspace
```

The Temporal TLS tests also need `AGENTD_TEMPORAL_ADDRESS`, and the Postgres plain-server case `DATABASE_URL`.

## The development stack

`docker/docker-compose.yml` runs the stack the [quickstart](../README.md#quickstart) starts, with the settings in
`docker/.env`. It runs the production code paths: vault credentials are sealed in Postgres under
`AGENTD_SECRET_KEYS` as on the default store in production, the AWS stores run on LocalStack as they run on AWS,
and API keys come from `agentd keys create`. Only the secrets differ: `docker/.env.example` ships fixed values for
a stack on your own machine.
