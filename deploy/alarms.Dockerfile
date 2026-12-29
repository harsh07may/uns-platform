# The alarms service, for the test stack. See historian.Dockerfile, which says
# why it packages a binary the host built.
FROM ubuntu:24.04

COPY --chmod=0755 deploy/with-secrets.sh /usr/local/bin/with-secrets
COPY engine/target/release/alarms /usr/local/bin/alarms

ENTRYPOINT ["with-secrets", "alarms"]
