# agentd: multi-stage build, cargo then a minimal runtime. Both stages are
# Debian trixie, so the binary links against the glibc it runs with.
FROM rust:1.100-slim-trixie AS builder
WORKDIR /build
# make and a C++ compiler: the Kafka client builds librdkafka, whose configure needs both, and OpenSSL's
# headers for its TLS. protoc and the well-known protobuf types: the Temporal SDK compiles its protobuf definitions.
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config make g++ protobuf-compiler libprotobuf-dev \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY conformance ./conformance
RUN cargo build --release --locked -p api

FROM debian:trixie-slim AS runtime
# libssl3t64: librdkafka's TLS links the system OpenSSL, which trusts the same CA store.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3t64 && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 agentd \
    && useradd --system --uid 10001 --gid 10001 agentd
# Numeric, so a pod with runAsNonRoot and no runAsUser can verify the user is not root.
USER 10001:10001
COPY --from=builder /build/target/release/agentd /usr/local/bin/agentd
ENV AGENTD_ADDR=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/agentd"]
