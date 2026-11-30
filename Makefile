# Message contracts are defined once in schemas/ and generated into Go. CI fails on drift,
# so a schema change without a regeneration cannot merge.
GEN_OUT := internal/contracts/contracts.go
SCHEMAS := $(wildcard schemas/*.schema.json)

COMPOSE     := docker compose -f deploy/docker-compose.yml
COMPOSE_DEV := docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.dev.yml

.PHONY: gen test lint e2e certs up dev down clean

## gen: regenerate Go types from the schemas
gen: $(GEN_OUT)

$(GEN_OUT): $(SCHEMAS) tools.go go.mod
	@mkdir -p $(dir $@)
	go run github.com/atombender/go-jsonschema \
		--package contracts \
		--struct-name-from-title \
		--only-models \
		--tags json \
		--output $@ \
		$(SCHEMAS)
	gofmt -w $@

## test: unit tests (no containers required)
test:
	go test ./...

## lint: vet and staticcheck
lint:
	go vet ./...
	go run honnef.co/go/tools/cmd/staticcheck ./...

## e2e: integration and end-to-end tests against the dev stack. RUN filters by name.
e2e:
	go test -tags e2e -count=1 -timeout 30m ./e2e/... $(if $(RUN),-run $(RUN),)

## certs: generate the local CA and client certificates
certs:
	./deploy/certs/make-certs.sh

## up: production-shaped stack only. Cannot start the test fixtures by design.
up:
	$(COMPOSE) up -d

## dev: production stack plus the test-only fixtures (OPC UA test server, Toxiproxy)
dev:
	$(COMPOSE_DEV) up -d

down:
	$(COMPOSE_DEV) down -v

clean:
	rm -f $(GEN_OUT)
