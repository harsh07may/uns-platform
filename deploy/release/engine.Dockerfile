# The four Rust services, compiled in the container: an install needs Docker
# and nothing else. deploy/*.Dockerfile package a binary the host built, for a
# sandbox whose containers cannot reach crates.io; the test stack uses those.
#
# One build stage and a target per service, because they share a workspace and
# nearly all of their dependencies.
FROM rust:1.100-bookworm AS build
WORKDIR /src
# The crates compile the message schemas in, so they are part of the source.
COPY schemas schemas
COPY engine engine
WORKDIR /src/engine
# The caches make the next build compile only what changed. A cache is not
# part of the image, so the binaries are copied out of it here.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,id=uns-engine-target,target=/src/engine/target,sharing=locked \
    cargo build --release --locked -p historian -p modelling -p control -p alarms \
    && mkdir -p /out \
    && cp target/release/historian target/release/modelling target/release/control target/release/alarms /out/

# Nothing is installed: the binaries carry their own TLS and name the broker's
# CA explicitly. bash, which the healthchecks use, is already there.
FROM ubuntu:24.04 AS runtime
COPY --chmod=0755 deploy/with-secrets.sh /usr/local/bin/with-secrets

FROM runtime AS historian
COPY --from=build /out/historian /usr/local/bin/historian
ENTRYPOINT ["with-secrets", "historian"]

FROM runtime AS modelling
COPY --from=build /out/modelling /usr/local/bin/modelling
ENTRYPOINT ["with-secrets", "modelling"]

FROM runtime AS control
COPY --from=build /out/control /usr/local/bin/control
ENTRYPOINT ["with-secrets", "control"]

FROM runtime AS alarms
COPY --from=build /out/alarms /usr/local/bin/alarms
ENTRYPOINT ["with-secrets", "alarms"]
