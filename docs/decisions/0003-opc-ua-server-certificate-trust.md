# 3. The OPC UA server certificate is not yet verified

## Status

Accepted for Plan 1 as a known gap. Needs a home in a later plan.

## Context

The gateway's OPC UA sessions can run Basic256Sha256 with Sign & Encrypt, and
the global constraints require that in production; `None` is accepted only with
`GW_ALLOW_INSECURE=1`, which the dev stack sets.

What the gateway does today is take whatever server certificate `GetEndpoints`
returns and hand it to `opcua.SecurityFromEndpoint`
(`gateway/internal/source/source.go`). There is no trust list, no fingerprint
check, and no comparison of the server's application URI against configuration.

So Sign & Encrypt protects the traffic from a passive listener on the PLC
network, but not from anything that can answer on the endpoint address. On a
flat PLC network — which the spec says is the only network the gateway touches —
that is the threat that matters. The spec's security section asks for
"certificates trusted explicitly on both sides, expiry monitored". The server
side of that exists: the gateway presents a client certificate and the PLC is
expected to trust it. The client side does not.

The gateway also generates a fresh self-signed client certificate per process,
so a PLC with a strict trust list rejects it until an operator trusts it again
after every restart. That is the same decision from the other direction.

## Decision

Plan 1 ships without server certificate verification, and this file is the
record so it is not mistaken for something that was considered and deemed
unnecessary.

It is not in any of the five plans. It belongs with the configuration work,
because the trust anchor has to be configurable per source: the smallest useful
version is a `server_certificate_sha256` field on a source that the gateway
refuses to connect without matching, plus a long-lived client certificate on
disk rather than one per process.

## Alternatives considered

**Implement it now.** It changes the gateway config schema, which is a contract,
and the schema and the control API that writes it are Plan 3's subject. Adding a
field here that Plan 3 then has to deploy, validate and browse would be the
wrong order.

**Pin the certificate from the first successful connection.** Trust-on-first-use
needs somewhere to persist the pin and a way for an operator to reset it after a
legitimate PLC replacement, which is the same configuration work.

**Say nothing and rely on the network being trusted.** The spec says otherwise,
and an undocumented gap reads as a decision nobody made.

## Consequences

- An attacker who can answer on a PLC's endpoint address can present any
  certificate and the gateway will encrypt to it. The data is read-only in that
  direction — the gateway never writes to a PLC, which `TestNoWriteCalls`
  enforces — so the exposure is false readings into the historian rather than
  control of a machine. False readings into the historian are still bad: they
  are what the KPIs are computed from.
- Until this is done, "Basic256Sha256 Sign & Encrypt" should be read as
  "encrypted", not "authenticated".
- Nothing in CI covers it, because there is nothing to cover.

## Verified by

Nothing. That is the point of the file.
