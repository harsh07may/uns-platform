# The two Go services, compiled in the container: the edge runtime, and egress,
# which sends data to other systems. See engine.Dockerfile.
FROM golang:1.26-bookworm AS build
WORKDIR /src
COPY gateway .
ARG VERSION=dev
RUN --mount=type=cache,target=/go/pkg/mod \
    --mount=type=cache,target=/root/.cache/go-build \
    CGO_ENABLED=0 go build -trimpath \
        -ldflags "-s -w -X uns/gateway/internal/health.Version=${VERSION}" \
        -o /out/ ./cmd/gateway ./cmd/egress

# alpine for a shell and wget, which the healthcheck uses, and for the public
# certificate authorities, which egress checks other systems against. The
# binaries are static and need nothing from it.
FROM alpine:3.21 AS egress
COPY --from=build /out/egress /usr/local/bin/egress
# The queues' directory, for a fresh volume.
RUN mkdir -p /var/lib/uns-egress
ENTRYPOINT ["/usr/local/bin/egress"]

FROM alpine:3.21 AS gateway
COPY --from=build /out/gateway /usr/local/bin/gateway
# The write-ahead buffer's directory, for a fresh volume.
RUN mkdir -p /var/lib/uns-gateway
ENTRYPOINT ["/usr/local/bin/gateway"]
