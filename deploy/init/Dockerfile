# Runs once at every start, before anything else: see init.sh.
FROM alpine:3.21

RUN apk add --no-cache bash openssl

COPY deploy/certs/make-certs.sh deploy/init/init.sh deploy/init/test.sh /init/
COPY deploy/mosquitto/acl.template /init/acl.template

ENTRYPOINT ["bash", "/init/init.sh"]
