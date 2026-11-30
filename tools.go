//go:build tools

// Package tools pins the versions of the code generators and linters used by `make gen`
// and CI, so a local run and a CI run produce byte-identical output. Nothing here is
// compiled into a shipped binary: the build tag excludes it from every normal build.
package tools

import (
	_ "github.com/atombender/go-jsonschema"
	_ "honnef.co/go/tools/cmd/staticcheck"
)
