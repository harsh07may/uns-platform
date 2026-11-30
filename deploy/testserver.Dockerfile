# Scripted OPC UA test server. Built from the engine workspace so drills run
# the same binary the Rust tests exercise.
FROM rust:1.97-slim AS build
WORKDIR /src
RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
COPY engine /src/engine
WORKDIR /src/engine
RUN cargo build --release -p opcua-testserver

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libssl3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/engine/target/release/opcua-testserver /usr/local/bin/opcua-testserver
# The server writes its own sample keypair here on first start.
ENV OPCUA_TESTSERVER_PKI=/var/lib/opcua-testserver/pki
RUN mkdir -p /var/lib/opcua-testserver/pki
ENTRYPOINT ["/usr/local/bin/opcua-testserver"]
