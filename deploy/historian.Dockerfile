# Historian sink.
#
# Like the other images here, it packages a binary built on the host: the build
# sandbox gives containers no route to the crates.io index, so `cargo build` in
# a container cannot resolve dependencies. `make historian-image` builds it
# first.
#
# ubuntu:24.04 to match the host's glibc. Nothing is installed: the binary
# carries its own TLS and needs no system CA store, since the broker's CA is
# mounted in and named explicitly.
FROM ubuntu:24.04

COPY --chmod=0755 deploy/with-secrets.sh /usr/local/bin/with-secrets
COPY engine/target/release/historian /usr/local/bin/historian

ENTRYPOINT ["with-secrets", "historian"]
