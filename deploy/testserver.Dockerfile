# Scripted OPC UA test server.
#
# This image packages a binary built on the host rather than compiling inside
# the container, because the build sandbox gives containers no route to the
# crates.io index: `cargo build` in a container fails at "download of
# config.json failed". `make testserver-image` runs the release build first.
#
# The base is ubuntu:24.04 to match the host's glibc (2.39). A debian:bookworm
# base carries glibc 2.36 and would not load a binary linked against 2.39.
# Nothing is installed: the binary needs only libc, libgcc and libm, which the
# base already carries. async-opcua brings its own crypto and pulls in no
# OpenSSL, and the server needs no system CA store, being a server that
# generates its own keypair and trusts client certificates.
FROM ubuntu:24.04

COPY engine/target/release/opcua-testserver /usr/local/bin/opcua-testserver

# The server writes its own sample keypair here on first start.
RUN mkdir -p /var/lib/opcua-testserver/pki

ENTRYPOINT ["/usr/local/bin/opcua-testserver"]
