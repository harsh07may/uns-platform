package config

import (
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
)

// DesiredTopic is where a gateway's configuration is published, retained.
func DesiredTopic(gatewayID string) string {
	return "config/" + gatewayID + "/desired"
}

// ReportedTopic is where a gateway answers, retained, so the last outcome is
// readable without waiting for the next deploy.
func ReportedTopic(gatewayID string) string {
	return "config/" + gatewayID + "/reported"
}

// Document is one program's configuration: how it is read, checked, numbered and
// kept. The gateway and egress each have one, and are told what to run in the
// same way.
type Document[C any] struct {
	// Dir is where the last good one is cached.
	Dir string
	// Parse reads a payload that is valid by its schema.
	Parse func([]byte) (*C, error)
	// Check applies the rules that depend on who is reading.
	Check func(*C) error
	// Revision is the configuration's own number.
	Revision func(*C) int
}

// HandleDesired is Document.Handle for the gateway.
func HandleDesired(
	payload []byte,
	current *contracts.GatewayConfig,
	s bootstrap.Settings,
	apply func(*contracts.GatewayConfig) error,
) (*contracts.GatewayConfig, contracts.ConfigReported) {
	return Document[contracts.GatewayConfig]{
		Dir:      s.DataDir,
		Parse:    Parse,
		Check:    func(c *contracts.GatewayConfig) error { return Validate(c, s) },
		Revision: func(c *contracts.GatewayConfig) int { return c.Revision },
	}.Handle(payload, current, apply)
}

// Handle decides what to do with a desired configuration and what to report
// back.
//
// The returned configuration is what the program should be running afterwards:
// the new one if it was applied, otherwise the one it was already running. A
// bad deploy must never take a line down, so every failure path keeps the
// current configuration.
//
// An empty report status means there is nothing to report. That happens for a
// revision at or below the one already running, which is the normal case on
// every reconnect: the desired message is retained, so the broker delivers it
// again, and re-applying it would restart every source for nothing.
func (d Document[C]) Handle(
	payload []byte,
	current *C,
	apply func(*C) error,
) (*C, contracts.ConfigReported) {
	// A payload that will not parse has no revision of its own, so a report
	// about it carries the revision the program is running. That is what an
	// operator needs beside the error, and the schema requires a revision of
	// at least 1 either way.
	fallbackRevision := 1
	if current != nil {
		fallbackRevision = d.Revision(current)
	}

	next, err := d.Parse(payload)
	if err != nil {
		return current, rejected(fallbackRevision, err)
	}
	revision := d.Revision(next)
	if err := d.Check(next); err != nil {
		return current, rejected(revision, err)
	}

	if current != nil && revision <= d.Revision(current) {
		return current, contracts.ConfigReported{}
	}

	if err := apply(next); err != nil {
		// The caller is responsible for having left the previous sources
		// running, or for restarting them; what matters here is that the
		// gateway keeps the configuration it had and says so.
		return current, failed(revision, err)
	}

	// The cache is what makes a restart during a broker outage possible. If it
	// cannot be written the configuration is running but the gateway is not
	// safe to restart, which is worth reporting rather than hiding.
	if err := save(d.Dir, next); err != nil {
		return next, failed(revision, err)
	}

	return next, contracts.ConfigReported{
		Revision: revision,
		Status:   contracts.ConfigReportedStatusApplied,
		Ts:       time.Now().UTC(),
	}
}

func rejected(revision int, err error) contracts.ConfigReported {
	msg := err.Error()
	return contracts.ConfigReported{
		Revision: revision,
		Status:   contracts.ConfigReportedStatusRejected,
		Ts:       time.Now().UTC(),
		Error:    &msg,
	}
}

func failed(revision int, err error) contracts.ConfigReported {
	msg := err.Error()
	return contracts.ConfigReported{
		Revision: revision,
		Status:   contracts.ConfigReportedStatusFailed,
		Ts:       time.Now().UTC(),
		Error:    &msg,
	}
}
