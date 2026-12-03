# Modelling engine.
#
# Like the other images here, it packages a binary built on the host: the build
# sandbox gives containers no route to the crates.io index, so `cargo build` in
# a container cannot resolve dependencies. `make modelling-image` builds it
# first.
#
# ubuntu:24.04 to match the host's glibc. Nothing is installed: the binary
# carries its own TLS and needs no system CA store, since the broker's CA is
# mounted in and named explicitly. bash is already there, and the compose
# healthcheck uses it to read /healthz.
FROM ubuntu:24.04

COPY engine/target/release/modelling /usr/local/bin/modelling

ENTRYPOINT ["/usr/local/bin/modelling"]
