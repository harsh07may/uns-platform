#!/usr/bin/env bash
# Tests of init.sh, run inside its own image by `make test-init`. Each one gets
# a state directory of its own, and they run at the same time.
set -uo pipefail

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fail() { echo "FAIL ${FUNCNAME[1]}: $*"; exit 1; }
init() { env "$@" bash /init/init.sh; }
# Everything init wrote except the ACL, which it writes afresh every time.
contents() { (cd "$STATE" && find . -type f ! -name acl -exec sha256sum {} + | sort -k2); }

all_files=(
    broker/{ca.crt,server.crt,server.key,broker.crt,broker.key,acl}
    {edge,egress,historian,modelling,control,alarms}/{ca.crt,tls.crt,tls.key}
    {db,historian,modelling,control,alarms,grafana}/db-password
    control/bootstrap-token grafana/admin-password
)

# Every certificate is signed by the CA beside it and matches its own key.
certificates_work() {
    local crt key
    for crt in "$STATE"/{edge,egress,historian,modelling,control,alarms}/tls.crt "$STATE"/broker/{server,broker}.crt; do
        key=${crt%.crt}.key
        openssl verify -CAfile "${crt%/*}/ca.crt" "$crt" >/dev/null 2>&1 || { echo "$crt is not signed by its CA"; return 1; }
        [[ "$(openssl x509 -in "$crt" -noout -pubkey)" == "$(openssl pkey -in "$key" -pubout)" ]] ||
            { echo "$crt does not match its key"; return 1; }
    done
}

creates_every_file() {
    init SITE=plant-1 >/dev/null || fail "init failed"
    local f
    for f in "${all_files[@]}"; do
        [[ -s "$STATE/$f" ]] || fail "$f is missing or empty"
    done
    for f in db/db-password control/bootstrap-token grafana/admin-password; do
        [[ "$(cat "$STATE/$f")" =~ ^[0-9a-f]{48}$ ]] || fail "$f is not 48 hex digits"
    done
    [[ "$(cat "$STATE/db/db-password")" != "$(cat "$STATE/control/bootstrap-token")" ]] || fail "one secret used twice"
    [[ "$(openssl x509 -in "$STATE/edge/tls.crt" -noout -subject)" == *"CN = edge"* ||
       "$(openssl x509 -in "$STATE/edge/tls.crt" -noout -subject)" == *"CN=edge"* ]] || fail "edge's certificate does not name it"
    certificates_work || fail "certificates"
}

second_run_changes_nothing() {
    init SITE=plant-1 >/dev/null || fail "first run"
    local before; before=$(contents)
    init SITE=plant-1 >/dev/null || fail "second run"
    [[ "$(contents)" == "$before" ]] || fail "files changed: $(diff <(echo "$before") <(contents))"
}

completes_a_half_finished_run() {
    init SITE=plant-1 >/dev/null || fail "first run"
    local password; password=$(cat "$STATE/control/db-password")
    # Killed while writing: an empty original, a missing copy, and
    # certificates that were started and not finished.
    : > "$STATE/db/db-password"
    rm "$STATE/edge/tls.key"
    : > "$STATE/pki/historian.crt"
    rm "$STATE/pki/server.key"
    # openssl rewrites this in place, so it can be cut off too.
    : > "$STATE/pki/ca.srl"
    init SITE=plant-1 >/dev/null || fail "second run"
    [[ -z "$(find "$STATE" -type f -empty)" ]] || fail "left empty: $(find "$STATE" -type f -empty)"
    [[ -z "$(find "$STATE" -name '*.tmp')" ]] || fail "left temporary files"
    local f
    for f in db historian modelling control grafana; do
        [[ "$(cat "$STATE/$f/db-password")" == "$password" ]] || fail "$f has a different database password"
    done
    certificates_work || fail "certificates"
}

# An install from before there was a sending service, when it is updated.
egress_joins_an_install_without_it() {
    init SITE=plant-1 CLIENTS="edge historian modelling control broker" >/dev/null || fail "first run"
    [[ ! -e "$STATE/egress" ]] || fail "the first run made egress already, so this tests nothing"
    local before added; before=$(contents)
    init SITE=plant-1 >/dev/null || fail "second run"
    local gone; gone=$(comm -23 <(sort <<< "$before") <(contents | sort))
    # openssl's own note of the last serial number is the one thing that moves.
    [[ -z "$(grep -v ' ./pki/ca.srl$' <<< "$gone")" ]] || fail "changed: $gone"
    added=$(cd "$STATE" && ls egress | tr '\n' ' ')
    [[ "$added" == "ca.crt password-key tls.crt tls.key " ]] || fail "egress has $added"
    cmp -s "$STATE/egress/password-key" "$STATE/control/password-key" || fail "egress has another key"
    certificates_work || fail "certificates"
}

egress_reads_the_site_and_writes_nothing_in_it() {
    init SITE=a >/dev/null || fail "init failed"
    local rules; rules=$(sed -n '/^user egress$/,/^user /{/^topic/p}' "$STATE/broker/acl")
    [[ "$rules" == $'topic read a/#\ntopic read _alarm/notice' ]] || fail "egress may: $rules"
}

alarms_joins_an_install_without_it() {
    init SITE=plant-1 CLIENTS="edge egress historian modelling control broker" >/dev/null || fail "first run"
    [[ ! -e "$STATE/alarms/tls.crt" ]] || fail "the first run made alarms already, so this tests nothing"
    init SITE=plant-1 >/dev/null || fail "second run"
    local added; added=$(cd "$STATE" && ls alarms | tr '\n' ' ')
    [[ "$added" == "ca.crt db-password tls.crt tls.key " ]] || fail "alarms has $added"
    cmp -s "$STATE/alarms/db-password" "$STATE/db/db-password" || fail "alarms has another password"
}

# It says what is wrong with the plant. It must not be able to say what the
# plant is doing.
alarms_writes_notices_and_nothing_else() {
    init SITE=a >/dev/null || fail "init failed"
    local writes; writes=$(sed -n '/^user alarms$/,/^user /{/^topic write/p}' "$STATE/broker/acl" | tr '\n' ' ')
    [[ "$writes" == "topic write _alarm/notice topic write _meta/alarms/# " ]] || fail "alarms may: $writes"
}

a_new_ca_reissues_every_certificate() {
    init SITE=plant-1 >/dev/null || fail "first run"
    rm "$STATE/pki/ca.key"
    init SITE=plant-1 >/dev/null || fail "second run"
    certificates_work || fail "certificates"
}

refuses_a_bad_site() {
    local site out
    for site in "Plant 1" "#" "+" "a/b" "" $'a\ntopic write #' -a raw _meta config discover; do
        if out=$(init SITE="$site" 2>&1); then fail "accepted '$site'"; fi
        [[ "$out" == *SITE* ]] || fail "'$site' refused without naming SITE: $out"
        [[ ! -e "$STATE/broker/acl" ]] || fail "'$site' left an ACL"
    done
}

acl_follows_site() {
    init SITE=a >/dev/null || fail "SITE=a"
    grep -qx 'topic write a/#' "$STATE/broker/acl" || fail "no grant for a"
    init SITE=b >/dev/null || fail "SITE=b"
    grep -qx 'topic write b/#' "$STATE/broker/acl" || fail "no grant for b"
    ! grep -q 'a/#$' <(grep -x 'topic write a/#' "$STATE/broker/acl") || fail "still grants a"
    ! grep -v '^#' "$STATE/broker/acl" | grep -q '@SITE@' || fail "placeholder left in"
    ! grep -q '^user tester' "$STATE/broker/acl" || fail "a product ACL has a test identity"
    printf 'user tester\ntopic readwrite #\n' > "$work/extra"
    init SITE=b EXTRA_ACL="$work/extra" >/dev/null || fail "EXTRA_ACL"
    grep -qx 'user tester' "$STATE/broker/acl" || fail "EXTRA_ACL was not appended"
}

says_why_openssl_failed() {
    init SITE=plant-1 >/dev/null || fail "first run"
    echo rubbish > "$STATE/pki/ca.key"
    rm "$STATE/pki/edge.crt"
    local out
    if out=$(init SITE=plant-1 2>&1); then fail "signed with a key that is not one"; fi
    [[ "$out" == *"private key"* ]] || fail "no reason given: $out"
}

given_secrets_are_used() {
    init SITE=demo DB_PASSWORD=uns CONTROL_TOKEN=local CLIENTS="gw1 historian modelling control broker" >/dev/null || fail "init failed"
    [[ "$(cat "$STATE/historian/db-password")" == uns ]] || fail "database password"
    [[ "$(cat "$STATE/control/bootstrap-token")" == local ]] || fail "bootstrap token"
    [[ -s "$STATE/gw1/tls.key" ]] || fail "no certificate for a client that was asked for"
}

ca_key_stays_private() {
    init SITE=plant-1 >/dev/null || fail "init failed"
    [[ "$(cd "$STATE" && find . -name 'ca.key')" == ./pki/ca.key ]] || fail "ca.key is in $(cd "$STATE" && find . -name ca.key)"
    local loose; loose=$(find "$STATE" -type f \( -name '*.key' -o -name '*password' -o -name '*-key' -o -name '*token' \) -perm /077)
    [[ -z "$loose" ]] || fail "readable by others: $loose"
    [[ "$(stat -c %u "$STATE/broker/server.key" "$STATE/db/db-password" "$STATE/grafana/admin-password" "$STATE/edge/tls.key" | tr '\n' ' ')" == "1883 70 472 0 " ]] ||
        fail "wrong owners"
}

the_password_key_is_shared_with_runtimes_only() {
    init SITE=plant-1 CLIENTS="edge site_b historian modelling control broker tester" >/dev/null || fail "first run"
    local key; key=$(cat "$STATE/control/password-key")
    [[ "$key" =~ ^[0-9a-f]{64}$ ]] || fail "not a key: $key"
    [[ "$(cd "$STATE" && find . -name password-key | sort | tr '\n' ' ')" == "./control/password-key ./edge/password-key ./site_b/password-key " ]] ||
        fail "it is in $(cd "$STATE" && find . -name password-key | tr '\n' ' ')"
    # Lost in one place, it comes back from another: a new one would leave
    # every stored password unreadable.
    rm "$STATE/control/password-key"
    init SITE=plant-1 >/dev/null || fail "second run"
    [[ "$(cat "$STATE/control/password-key")" == "$key" ]] || fail "control has another key"
    rm "$STATE/edge/password-key"
    init SITE=plant-1 >/dev/null || fail "third run"
    [[ "$(cat "$STATE/edge/password-key")" == "$key" ]] || fail "edge has another key"
}

tests=(alarms_joins_an_install_without_it alarms_writes_notices_and_nothing_else
    egress_joins_an_install_without_it egress_reads_the_site_and_writes_nothing_in_it
    the_password_key_is_shared_with_runtimes_only creates_every_file second_run_changes_nothing completes_a_half_finished_run
    a_new_ca_reissues_every_certificate refuses_a_bad_site acl_follows_site
    says_why_openssl_failed given_secrets_are_used ca_key_stays_private)
pids=()
for t in "${tests[@]}"; do
    (export STATE="$work/$t"; mkdir -p "$STATE"; "$t" && echo "ok $t") &
    pids+=($!)
done
status=0
for p in "${pids[@]}"; do wait "$p" || status=1; done
exit $status
