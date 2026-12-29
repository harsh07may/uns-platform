# The edge gateway and egress, for the test stack.
#
# Like the test server image, this packages binaries built on the host: the
# build sandbox gives containers no route to proxy.golang.org, so `go build` in
# a container cannot resolve the module cache. `make gateway-image` builds them
# first with CGO_ENABLED=0, so the results are static binaries.
#
# The base is alpine for a shell and coreutils, which make the container worth
# exec'ing into during a drill. A static Go binary needs nothing from it.
FROM alpine:3.21 AS egress
COPY gateway/build/egress /usr/local/bin/egress
RUN mkdir -p /var/lib/uns-egress
ENTRYPOINT ["/usr/local/bin/egress"]

FROM alpine:3.21 AS gateway
COPY gateway/build/gateway /usr/local/bin/gateway
# Certificates and the write-ahead buffer are mounted in; the buffer's
# directory is created here so the gateway starts on a fresh volume.
RUN mkdir -p /var/lib/uns-gateway
ENTRYPOINT ["/usr/local/bin/gateway"]
