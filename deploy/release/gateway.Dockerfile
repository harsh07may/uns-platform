# The edge runtime, compiled in the container. See engine.Dockerfile.
FROM golang:1.24-bookworm AS build
WORKDIR /src
COPY gateway .
ARG VERSION=dev
RUN --mount=type=cache,target=/go/pkg/mod \
    --mount=type=cache,target=/root/.cache/go-build \
    CGO_ENABLED=0 go build -trimpath \
        -ldflags "-s -w -X uns/gateway/internal/health.Version=${VERSION}" \
        -o /out/gateway ./cmd/gateway

# alpine for a shell and wget, which the healthcheck uses. The binary is
# static and needs nothing from it.
FROM alpine:3.21
COPY --from=build /out/gateway /usr/local/bin/gateway
# The write-ahead buffer's directory, for a fresh volume.
RUN mkdir -p /var/lib/uns-gateway
ENTRYPOINT ["/usr/local/bin/gateway"]
