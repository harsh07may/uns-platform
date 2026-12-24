#!/bin/sh
# Hands a service its secrets as the environment variables it reads, from the
# files deploy/init/init.sh made, then becomes that service. A variable that is
# already set wins, so an install can point a service at another database.
#
# The password is hex, so it needs no escaping in the URL.
set -eu

secrets=/secrets
if [ -z "${DATABASE_URL:-}" ] && [ -s "$secrets/db-password" ]; then
    DATABASE_URL="postgres://uns:$(cat "$secrets/db-password")@timescale:5432/uns"
    export DATABASE_URL
fi
if [ -z "${CONTROL_API_TOKEN:-}" ] && [ -s "$secrets/bootstrap-token" ]; then
    CONTROL_API_TOKEN=$(cat "$secrets/bootstrap-token")
    export CONTROL_API_TOKEN
fi

exec "$@"
