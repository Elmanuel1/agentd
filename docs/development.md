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
