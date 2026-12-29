#!/usr/bin/env bash
# Certificates: one CA, one broker certificate, and a client certificate per
# service. The client CN is the MQTT username the broker's ACL is applied to,
# so the names here must match deploy/mosquitto/acl.template.
#
# deploy/init/init.sh runs this for an install, whose CA is then its own.
# `make certs` runs it for the test stack, into deploy/certs/out, where the
# tests that run on the host find what they need.
#
#   OUT      where to write (default: out, beside this script)
#   CLIENTS  who gets a client certificate, space-separated
#   FORCE=1  reissue everything
#
# Whatever is there and finished is left alone, because regenerating it would
# invalidate the sessions of a running stack.
#
# A certificate is moved into place last, after its key, so one that exists is
# one that was finished. An interrupted run is completed by the next.
set -euo pipefail

cd "$(dirname "$0")"
out=${OUT:-out}
days=3650
read -ra clients <<< "${CLIENTS:-gw1 gw_lab_1 egress historian modelling control broker tester}"

have() { [[ -s "$out/$1.crt" && -s "$out/$1.key" ]]; }

# openssl talks through every success, so it is heard only when it fails.
quiet() {
    local said
    said=$("$@" 2>&1) || { echo "$said" >&2; return 1; }
}

# issue <name> <CN> <extensions>
issue() {
    echo "issuing certificate $1"
    # Without its serial file openssl picks a random serial. With one that an
    # interrupted run left empty, it refuses to sign anything ever again.
    rm -f "$out/$1.crt" "$out/ca.srl"
    quiet openssl req -newkey rsa:2048 -nodes -sha256 \
        -keyout "$out/$1.key" -out "$out/$1.csr" -subj "/O=uns-local/CN=$2"
    quiet openssl x509 -req -in "$out/$1.csr" -sha256 -days "$days" \
        -CA "$out/ca.crt" -CAkey "$out/ca.key" -CAcreateserial \
        -extfile <(printf '%b' "$3") -out "$out/$1.crt.tmp"
    # The host-run tests read these as another user.
    chmod 0644 "$out/$1.crt.tmp"
    mv "$out/$1.crt.tmp" "$out/$1.crt"
}

mkdir -p "$out"

# A new CA makes every certificate from the old one worthless, so they go
# first: one left behind would look finished.
if [[ "${FORCE:-0}" == "1" ]] || ! have ca; then
    rm -f "$out"/*.crt
    echo "issuing CA"
    quiet openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days "$days" \
        -keyout "$out/ca.key" -out "$out/ca.crt.tmp" \
        -subj "/O=uns-local/CN=uns-local-ca"
    chmod 0600 "$out/ca.key"
    chmod 0644 "$out/ca.crt.tmp"
    mv "$out/ca.crt.tmp" "$out/ca.crt"
fi

# The broker is reached as localhost from the host, as mosquitto from inside
# the compose network, and as toxiproxy when a drill routes a client through
# the proxy, so all three names are in the SAN. A client then verifies the name
# it actually dialled rather than being told to skip the check.
if ! have server; then
    issue server localhost 'subjectAltName=DNS:localhost,DNS:mosquitto,DNS:toxiproxy,IP:127.0.0.1\nextendedKeyUsage=serverAuth\nbasicConstraints=critical,CA:FALSE\n'
fi

for c in "${clients[@]}"; do
    have "$c" || issue "$c" "$c" 'extendedKeyUsage=clientAuth\nbasicConstraints=critical,CA:FALSE\n'
done

echo "certificates are in $(cd "$out" && pwd)"
