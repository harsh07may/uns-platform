# Phase 0: Installable Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** On a clean machine with only Docker, one command brings up an empty, healthy platform on `http://localhost:8088`.

**Architecture:** `deploy/compose.yml` is the product; `deploy/compose.test.yml` overlays the test servers, demo line and fixed development credentials. A one-shot `init` service creates certificates, passwords and the broker ACL in a volume on first start, and each service mounts only its own directory of it. Release images compile inside Docker; the host-built images stay for the sandbox, selected by the overlay.

**Tech Stack:** Docker Engine 26+ (volume `subpath`), Compose v2.30+, Alpine/openssl for `init`, Rust 1.100, Go 1.24, Node 22, Mosquitto 2.0.20, TimescaleDB 2.17.2-pg16.

**Spec:** `docs/strategy/2026-12-21-platform-parity.md`, Phase 0 and section 4.

## Departures from the spec

1. **`init` generates the secrets, not `make up`.** The spec has `make up` write `deploy/.env`. `make` is not on a machine with only Docker, and on Windows it never is. `docker compose -f deploy/compose.yml up -d` therefore does everything; `make up` is a wrapper around it. `deploy/.env` stays as an optional file of choices (site, port), never secrets.
2. **The stack-up one-shot bug is already fixed** (`Makefile`, `ONE_SHOT`). Task 5 only extends the list.
3. **The compose project is `uns-platform`; the test stack keeps `uns`.** Sharing a name would mount an existing developer's `uns_timescale-data`, whose password is `uns`, under a generated one.

## Global Constraints

- The product needs Docker and nothing else: no `make`, no host toolchain, no shell script the person runs.
- No secret has a default in `compose.yml`. Fixed credentials (`uns`, `local-development-token`) appear only in `compose.test.yml`.
- `init` never replaces a secret or certificate that exists. It re-renders the ACL on every start.
- Secrets are 24 random bytes in lowercase hex, so they need no escaping in a URL.
- The product publishes one host port: `${UNS_PORT:-8088}`. Postgres, the broker, metrics and the control API are not published.
- The runtime's id is `edge`. The site is `${SITE:-plant-1}`, matching `^[a-z0-9][a-z0-9_-]*$`, and is the first level of the UNS tree.
- `make stack-up`, `make e2e` and `make test-integration` keep working, with the same ports, credentials and project name.
- Every file is LF (`.gitattributes`).
- Mutation is the acceptance criterion: each task's test must fail when the stated mutation is applied.

## Review Focus

1. **Second start.** `down` then `up` must keep every password and certificate, or Postgres refuses every service. Task 3.
2. **Invalid `SITE`** (`Plant 1`, `raw`, `#`). It becomes a broker ACL line, so `#` would grant everything. `init` must exit non-zero naming the rule, and nothing else starts. Task 3.
3. **All stored models rejected.** "Empty is healthy" must not make "every model is broken" healthy. Task 1.
4. **A half-finished first start.** `init` killed midway must complete the missing pieces next time, not leave an empty password file. Task 3.
5. **One service reading another's key.** A compromised gateway must not find the CA key, the database password or the control certificate in its container. Task 5.

## Not in this plan

- **Activating a model needs an engine restart.** The engine reads active models only at start. An empty install therefore cannot get from "model activated" to "values in the tree" without a terminal. That is Phase 2's done-when, and Phase 2 must include it.
- `edge` does not appear on the Gateways page until it is configured. The README names it; Phase 2 replaces that page.
- Publishing images to a registry.

## File Structure

| File | Responsibility |
| --- | --- |
| `deploy/compose.yml` | The product. |
| `deploy/compose.test.yml` | Overlay: test rig, host-built images, published ports, fixed credentials. |
| `deploy/init/Dockerfile`, `deploy/init/init.sh` | First-start certificates, secrets and ACL. |
| `deploy/init/test.sh` | Tests of `init.sh`, run inside its image. |
| `deploy/certs/make-certs.sh` | The only certificate issuer; gains `OUT` and `CLIENTS`. |
| `deploy/mosquitto/acl.template`, `acl.test` | Product ACL with `@SITE@`; test identities. |
| `deploy/with-secrets.sh` | Entrypoint: secret files to environment, then `exec`. |
| `deploy/release/{engine,gateway,web}.Dockerfile` | Images that compile themselves. |
| `deploy/.env.example` | The optional choices, documented. |
| `e2e/install_test.go` | The clean-install test, behind build tag `install`. |

Removed: `deploy/docker-compose.yml`, `deploy/mosquitto/acl`.

---

### Task 1: An engine with no models is healthy

**Files:** Modify `engine/crates/modelling/src/metrics.rs`, `engine/crates/modelling/src/service.rs` (`boot`), `deploy/docker-compose.yml` (healthcheck comment)

**Interfaces — Produces:** `Metrics::set_booted(&self)`, called once at the end of `service::boot`. `Readiness` replaces `NoModelLoaded` with `Starting` (503, `"starting\n"`) and `AllModelsRejected` (503, `"every active model was rejected\n"`).

- [ ] **Step 1: Failing test** in `metrics.rs`:

```rust
#[test]
fn an_engine_with_nothing_to_run_is_ready_but_one_that_could_run_nothing_is_not() {
    let m = Metrics::new();
    assert_eq!(m.readiness_at(0), Readiness::Starting);
    m.set_booted();
    assert_eq!(m.readiness_at(0), Readiness::Ready);
    m.set(Id::ModelsRejected, 2);
    assert_eq!(m.readiness_at(0), Readiness::AllModelsRejected);
    m.set_models_loaded(1);
    assert_eq!(m.readiness_at(0), Readiness::Ready);
}
```

- [ ] **Step 2:** `cd engine && cargo test -p modelling metrics` — FAIL, `Starting` not found.
- [ ] **Step 3: Implement.** A replay must still answer 200 as today, so `Starting` applies only while not booted **and** no model is loaded. Update existing tests that name `NoModelLoaded`.
- [ ] **Step 4:** Same command, PASS. Then `cargo clippy --all-targets -- -D warnings`.
- [ ] **Step 5: Mutation** — return `Ready` for zero models regardless of `ModelsRejected`; the test must fail. Revert.
- [ ] **Step 6: Commit** — `modelling: an engine with no models is healthy, one that rejected them all is not`

### Task 2: One broker rule for every runtime

**Files:** Create `deploy/mosquitto/acl.template`, `deploy/mosquitto/acl.test`; Delete `deploy/mosquitto/acl`; Modify `Makefile`, `deploy/docker-compose.yml`, `.gitignore`, `e2e/stack_test.go`

**Interfaces — Produces:** `acl.template` with the literal `@SITE@`; rendered ACL = template with `@SITE@` replaced, then `acl.test` appended for the test stack. Until Task 5, `make certs` renders it to `deploy/mosquitto/out/acl` (git-ignored) with `SITE=demo`.

- [ ] **Step 1: Failing test** `TestRuntimeWritesOnlyItsOwnNamespace` in `e2e/stack_test.go`, table-driven with the existing `connect` and `publishReason` helpers (`>= 0x80` is refused):

| identity | allowed | refused |
| --- | --- | --- |
| `gw1` | `raw/gw1/x`, `_meta/gw1/health`, `config/gw1/reported`, `discover/gw1/response` | `raw/gw_lab_1/x`, `config/gw1/desired`, `config/gw_lab_1/reported`, `discover/gw_lab_1/response`, `demo/x` |
| `modelling` | `demo/x`, `_meta/modelling/health` | `raw/gw1/x`, `config/gw1/desired`, `other/x` |

- [ ] **Step 2:** `make stack-up && make e2e RUN=TestRuntimeWritesOnlyItsOwnNamespace` — passes on the per-gateway blocks. This pins behaviour before the change.
- [ ] **Step 3: Write `acl.template`:** the `historian`, `modelling` (`topic write @SITE@/#`) and `control` blocks unchanged, `user broker` with `topic write config/_healthcheck` and nothing else, and instead of the two gateway blocks:

```
pattern write raw/%u/#
pattern write _meta/%u/#
pattern read config/%u/desired
pattern write config/%u/reported
pattern read discover/%u/request
pattern write discover/%u/response
```

State in a comment that patterns apply to every identity, so the engine may now write `raw/modelling/#`, and that no gateway can be called that. `acl.test` holds the `tester` block.
- [ ] **Step 4:** Rerun Step 2, then `make e2e-stack` — PASS.
- [ ] **Step 5: Mutation** — change `raw/%u/#` to `raw/#`; the test must fail. Revert.
- [ ] **Step 6: Commit** — `broker: a runtime needs a certificate and no ACL block of its own`

### Task 3: `init` creates what an install needs, once

**Files:** Create `deploy/init/Dockerfile`, `deploy/init/init.sh`, `deploy/init/test.sh`; Modify `deploy/certs/make-certs.sh`, `Makefile` (`test-init`, added to `test`), `.github/workflows/ci.yml`

**Interfaces — Produces:**
- `make-certs.sh` honours `OUT` (default `out`) and `CLIENTS` (space-separated; default today's list).
- `init.sh` reads `SITE`, `CLIENTS` (default `edge historian modelling control broker`), `DB_PASSWORD` and `CONTROL_TOKEN` (used if set, otherwise generated), and `EXTRA_ACL` (file to append). It writes:

| Directory in `/state` | Contents |
| --- | --- |
| `pki/` | The CA and its key. Mounted by `init` alone. |
| `broker/` | `ca.crt`, `server.crt`, `server.key`, `broker.crt`, `broker.key`, `acl` |
| `<client>/` | `ca.crt`, `tls.crt`, `tls.key` |
| `db/` | `db-password` |
| `historian/`, `modelling/`, `control/`, `grafana/` | also `db-password` |
| `control/` | also `bootstrap-token` |
| `grafana/` | also `admin-password` |

- [ ] **Step 1: Failing tests** in `test.sh`, each a function run against a fresh `/state`, printing `ok <name>` or exiting 1:
  - `creates_every_file` — every path above exists and is non-empty; both generated secrets match `^[0-9a-f]{48}$`.
  - `second_run_changes_nothing` — `sha256sum` of every file except the ACL is identical after a second run.
  - `completes_a_half_finished_run` — truncate `db/db-password`, delete `edge/tls.key`; rerun leaves no empty file, and all five `db-password` files are equal.
  - `refuses_a_bad_site` — each of `"Plant 1"`, `"#"`, `"+"`, `"a/b"`, `""`, `raw`, `_meta`, `config`, `discover` exits non-zero, prints `SITE`, and leaves no `broker/acl`.
  - `acl_follows_site` — run with `SITE=a`, then `SITE=b`; the ACL has `topic write b/#` and no `a/#` or `@SITE@`.
  - `given_secrets_are_used` — `DB_PASSWORD=uns` gives a file holding exactly `uns`.
  - `ca_key_stays_private` — `ca.key` exists only under `pki/`.
- [ ] **Step 2:** `make test-init` (builds the image, runs `test.sh` in it) — FAIL, no `init.sh`.
- [ ] **Step 3: Implement `init.sh`.** Write every file to `<name>.tmp` and `mv` it, so an interrupted run never leaves a partial one. Treat an empty file as absent. `db/db-password` is the original and the others copy it. Validate `SITE` before writing anything. Keys are readable by the user of the container that mounts them: the broker runs as uid 1883, Postgres as 70, Grafana as 472, ours as root.
- [ ] **Step 4:** `make test-init` — PASS. Add it to CI as a job.
- [ ] **Step 5: Mutation** — remove the "already exists" check on the password; `second_run_changes_nothing` must fail. Revert.
- [ ] **Step 6: Commit** — `deploy: an init service issues certificates and secrets on first start`

### Task 4: Images that build with only Docker

**Files:** Create `deploy/release/engine.Dockerfile`, `deploy/release/gateway.Dockerfile`, `deploy/release/web.Dockerfile`, `deploy/with-secrets.sh`; Modify `Makefile` (`images`), `.dockerignore`

**Interfaces — Produces:**
- `engine.Dockerfile` targets `historian`, `modelling`, `control`, each `ubuntu:24.04` with its binary, sharing one `rust:1.100-bookworm` build stage (`cargo build --release --locked`). It copies `engine/` and `schemas/`; the crates `include_str!` the schemas.
- `gateway.Dockerfile` with `ARG VERSION=dev`, set through the existing `-X uns/gateway/internal/health.Version`.
- `with-secrets.sh`: exports `DATABASE_URL=postgres://uns:<db-password>@timescale:5432/uns` and `CONTROL_API_TOKEN` when `/secrets/db-password` or `/secrets/bootstrap-token` exists and the variable is unset, then `exec "$@"`. It is the `ENTRYPOINT` of the three engine images.

- [ ] **Step 1: Failing check** — `docker build -f deploy/release/engine.Dockerfile --target control -t uns-control:release .` — FAIL, no such file.
- [ ] **Step 2: Implement** the three files. Use `RUN --mount=type=cache` for the cargo registry and target, the Go build cache and npm, and copy binaries out of the cache mount within the same `RUN`.
- [ ] **Step 3:** `make images`, then `docker run --rm <image> --help` for the three engine images — each prints usage and exits 0. For `gateway`, running with no environment must exit non-zero naming `GW_ID`; for `web`, `nginx -t` passes. The first engine build takes about ten minutes; rebuilding after touching one crate must reuse the dependency cache.
- [ ] **Step 4:** Check the secret path: with a mounted `/secrets/db-password` holding `abc`, `with-secrets.sh sh -c 'echo $DATABASE_URL'` prints `postgres://uns:abc@timescale:5432/uns`; with `DATABASE_URL=x` set it prints `x`.
- [ ] **Step 5: Commit** — `deploy: release images compile inside Docker`

### Task 5: The product, and the test rig on top of it

**Files:** Create `deploy/compose.yml`, `deploy/compose.test.yml`, `deploy/.env.example`; Delete `deploy/docker-compose.yml`; Modify `Makefile`, `e2e/helpers.go`, `e2e/modelling_test.go` (two direct `exec.Command` calls), `engine/crates/control/src/main.rs`, `.github/workflows/ci.yml`, `deploy/grafana/provisioning/datasources/timescale.yaml`, `.gitignore`

**Interfaces:**
- Consumes: the `/state` layout (Task 3), release images and `with-secrets.sh` (Task 4).
- Produces: `make up`, `make down` (keeps data); `composeFiles = []string{"../deploy/compose.yml", "../deploy/compose.test.yml"}` in `e2e/helpers.go`; `--writable-root` also read from `CONTROL_WRITABLE_ROOTS`.

- [ ] **Step 1: Failing check** — `docker compose -f deploy/compose.yml config --services | sort` must print exactly `control edge historian init modelling mosquitto timescale web`. FAIL, no such file.
- [ ] **Step 2: Write `compose.yml`** (`name: uns-platform`), moving each service with its healthcheck and comments:
  - `init` mounts all of `state`. Everything that needs a secret depends on it with `service_completed_successfully` and mounts only its own directory: `{type: volume, source: state, target: /secrets, read_only: true, volume: {subpath: <name>}}`.
  - `timescale` uses `POSTGRES_PASSWORD_FILE: /secrets/db-password`; the broker healthcheck uses `broker.crt`.
  - `modelling` has no `--seed-dir`. `control` gets `SITE` and `CONTROL_WRITABLE_ROOTS` from `${SITE:-plant-1}`.
  - `edge` has `GW_ID: edge` and `GW_ALLOW_INSECURE: ${ALLOW_UNENCRYPTED_DEVICES:-0}`.
  - `grafana` is behind `profiles: [grafana]`, with no anonymous access and its admin password from its file.
  - `web` is the only service with `ports`.
- [ ] **Step 3: Write `compose.test.yml`** (`name: uns`): `testserver`, `testserver-rig`, `gateway` (`gw1`), `gateway-lab`, `rig-config`, `toxiproxy`; today's published ports; host-built Dockerfiles; `--seed-dir /models`; Grafana always on with anonymous read; `edge` disabled with a never-enabled profile. `init` gets `SITE=demo`, `DB_PASSWORD=uns`, `CONTROL_TOKEN=local-development-token`, the extra clients `gw1 gw_lab_1 tester`, `EXTRA_ACL`, and `deploy/certs/out` bind-mounted as its `pki/` so host-run tests find the same certificates.
- [ ] **Step 4:** Point `Makefile`'s `COMPOSE` and the e2e helper at both files. Add `init` to `ONE_SHOT`, checking each one-shot's exit status. Step 1's check must now PASS.
- [ ] **Step 5: Isolation check** — in a running product, `docker compose -f deploy/compose.yml exec edge ls /secrets` prints exactly `ca.crt tls.crt tls.key`.
- [ ] **Step 6:** `make stack-up && make e2e`, then `make test-integration`. Everything that passed on `47f0e7e` passes. Known failures there: `TestReplayRate` on slow machines, and `gateway/internal/source` not compiling under the `integration` tag.
- [ ] **Step 7: Commit** — `deploy: the product in one compose file, the test rig in an overlay`

### Task 6: Prove the clean install, and document it

**Files:** Create `e2e/install_test.go` (build tag `install`); Modify `Makefile` (`test-install`), `.github/workflows/ci.yml`, `README.md`, `web/README.md`, `CLAUDE.md`, `docs/strategy/2026-12-21-platform-parity.md`

- [ ] **Step 1: Write `TestCleanInstall`.** It runs `docker compose -f ../deploy/compose.yml -p uns-install-test up -d --build --wait` with `UNS_PORT=18088`, and always removes that project and its volumes afterwards. It uses its own project name so it can never touch a real install. Assertions, in order:
  - every service is healthy;
  - `GET /` is 200 and `GET /v1/setup` is `{"needed":true}`;
  - `POST /v1/setup` is 201, and with its cookie `GET /v1/overview` has empty `readings` and `models`;
  - `GET /v1/overview` with `Bearer local-development-token` is 401;
  - `PUT /v1/gateways/edge/config` with one Modbus source is 202, and within 30 s `GET /v1/gateways` lists `edge` as reported at that revision, which proves the certificate, ACL pattern and runtime work together;
  - after `down` (keeping volumes) and `up` again, signing in with the same password is 204.
- [ ] **Step 2:** `make test-install` — PASS.
- [ ] **Step 3: Mutation** — put `--seed-dir /models` and its mount into `compose.yml`; the empty-overview assertion must fail. Revert.
- [ ] **Step 4:** Add a CI job on a runner with no Go build or Rust setup step before the install, so a host dependency would show.
- [ ] **Step 5: By eye** — open the console on an empty install, on Windows. Each tab must say there is nothing yet rather than show the example-data banner or a blank panel. Fix copy if not.
- [ ] **Step 6: Document.** `README.md` opens with install: the one command, creating the administrator, `edge` as the gateway id to configure, `.env` choices, how to read the bootstrap token (`docker compose -f deploy/compose.yml exec control cat /secrets/bootstrap-token`), and stop, upgrade and wipe. The test stack moves under a "Developing" heading. Mark Phase 0 done in the strategy and record departures 1 and 3.
- [ ] **Step 7: Commit** — `A clean machine with Docker installs the platform with one command`
