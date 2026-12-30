#!/usr/bin/env bash
# Everything an install needs and nobody should have to make: certificates,
# passwords, and the broker's access rules. Compose runs it to completion
# before any other service starts.
#
# It creates each secret once and never replaces it. Postgres takes its
# password from the first start of its volume, so a second one would lock every
# service out. The access rules hold no secret and are written every time, so
# a changed SITE or a new version of the platform takes effect.
#
# Each service gets a directory of its own under /state and mounts only that,
# so one that is broken into finds its own credentials and nobody else's. The
# CA's key is in pki/, which only this container mounts.
#
#   SITE           first level of the UNS tree
#   CLIENTS        who gets a client certificate
#   DB_PASSWORD, CONTROL_TOKEN
#                  used instead of a generated secret (the test stack's are fixed)
#   EXTRA_ACL      file appended to the access rules (the test stack's identity)
set -euo pipefail
umask 077

state=${STATE:-/state}
here=$(dirname "$0")

# This goes into a broker rule and into every topic. A `#` there would let the
# engine write anything, another gateway's data included.
if [[ ! "${SITE-}" =~ ^[a-z0-9][a-z0-9_-]*$ ]]; then
    echo "SITE is '${SITE-}'. It must be lowercase letters, digits, '-' and '_', starting with a letter or digit, for example plant-1." >&2
    exit 1
fi
case $SITE in
raw | config | discover)
    echo "SITE is '$SITE', which the platform uses for its own topics. Choose another name, for example plant-1." >&2
    exit 1
    ;;
esac

# put <file> <owner uid> [mode]: stdin into place, whole or not at all.
put() {
    mkdir -p "$state/${1%/*}"
    chmod 0755 "$state/${1%/*}"
    cat > "$state/$1.tmp"
    chown "$2:$2" "$state/$1.tmp"
    chmod "${3:-0600}" "$state/$1.tmp"
    mv "$state/$1.tmp" "$state/$1"
}

# secret <file> <owner uid> <given value>: kept if it is there.
secret() {
    [[ -s "$state/$1" ]] && return
    printf '%s' "${3:-$(openssl rand -hex 24)}" | put "$1" "$2"
}

# The users the images run as.
root=0 postgres=70 grafana=472 mosquitto=1883

clients=${CLIENTS:-edge egress historian modelling control alarms broker}
mkdir -p "$state/pki"
OUT="$state/pki" CLIENTS="$clients" bash "$here/make-certs.sh"

for c in $clients; do
    if [[ "$c" == broker ]]; then
        put broker/broker.crt $mosquitto 0644 < "$state/pki/broker.crt"
        put broker/broker.key $mosquitto < "$state/pki/broker.key"
    else
        put "$c/ca.crt" $root 0644 < "$state/pki/ca.crt"
        put "$c/tls.crt" $root 0644 < "$state/pki/$c.crt"
        put "$c/tls.key" $root < "$state/pki/$c.key"
    fi
done
put broker/ca.crt $mosquitto 0644 < "$state/pki/ca.crt"
put broker/server.crt $mosquitto 0644 < "$state/pki/server.crt"
put broker/server.key $mosquitto < "$state/pki/server.key"

# Losing the original while a service still has its copy must not make a new
# one: Postgres would go on wanting the old.
if [[ ! -s "$state/db/db-password" && -s "$state/control/db-password" ]]; then
    put db/db-password $postgres < "$state/control/db-password"
fi
secret db/db-password $postgres "${DB_PASSWORD:-}"
for s in historian modelling control alarms; do
    put "$s/db-password" $root < "$state/db/db-password"
done
put grafana/db-password $grafana < "$state/db/db-password"
secret grafana/admin-password $grafana ""
secret control/bootstrap-token $root "${CONTROL_TOKEN:-}"

# Passwords of devices and destinations are sealed with this. control seals, and
# a runtime or egress opens, so those have it and nobody else does. As with the database's, a second key
# would leave every stored password unreadable, so a lost one is put back from
# whoever still has it.
openers=()
for c in $clients; do
    case $c in
    historian | modelling | control | alarms | broker | tester) ;;
    *) openers+=("$c") ;;
    esac
done
for r in "${openers[@]}"; do
    if [[ ! -s "$state/control/password-key" && -s "$state/$r/password-key" ]]; then
        put control/password-key $root < "$state/$r/password-key"
    fi
done
[[ -s "$state/control/password-key" ]] || openssl rand -hex 32 | put control/password-key $root
for r in "${openers[@]}"; do
    put "$r/password-key" $root < "$state/control/password-key"
done

{
    sed "s/@SITE@/$SITE/g" "$here/acl.template"
    if [[ -n "${EXTRA_ACL:-}" ]]; then cat "$EXTRA_ACL"; fi
} | put broker/acl $mosquitto

echo "ready: site $SITE"
