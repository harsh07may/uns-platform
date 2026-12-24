package config

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"uns/gateway/internal/contracts"
)

// desired builds a desired-configuration payload at the given revision.
func desired(t *testing.T, revision int, edit func(map[string]any)) []byte {
	t.Helper()
	var doc map[string]any
	if err := json.Unmarshal(secureConfig(), &doc); err != nil {
		t.Fatalf("decode base config: %v", err)
	}
	doc["revision"] = revision
	if edit != nil {
		edit(doc)
	}
	out, err := json.Marshal(doc)
	if err != nil {
		t.Fatalf("encode config: %v", err)
	}
	return out
}

// checkReport asserts the report matches its contract, since it is published
// for an operator and the control API to read.
func checkReport(t *testing.T, report contracts.ConfigReported) {
	t.Helper()
	b, err := json.Marshal(report)
	if err != nil {
		t.Fatalf("encode report: %v", err)
	}
	if err := contracts.ValidateBytes("config-reported", b); err != nil {
		t.Errorf("report does not match the config-reported schema: %v\n%s", err, b)
	}
}

func applied(c *contracts.GatewayConfig) error { return nil }

func TestAppliedSavesLastGood(t *testing.T) {
	s := settings(t)
	var gotApplied *contracts.GatewayConfig

	next, report := HandleDesired(desired(t, 5, nil), nil, s,
		func(c *contracts.GatewayConfig) error { gotApplied = c; return nil })

	checkReport(t, report)
	if report.Status != contracts.ConfigReportedStatusApplied {
		t.Fatalf("status = %q, want applied (error: %v)", report.Status, report.Error)
	}
	if report.Revision != 5 {
		t.Errorf("report revision = %d, want 5", report.Revision)
	}
	if next == nil || next.Revision != 5 {
		t.Fatalf("next = %+v, want the new configuration at revision 5", next)
	}
	if gotApplied == nil || gotApplied.Revision != 5 {
		t.Error("apply was not called with the new configuration")
	}

	cached, err := LoadLastGood(s.DataDir)
	if err != nil {
		t.Fatalf("LoadLastGood: %v", err)
	}
	if cached == nil || cached.Revision != 5 {
		t.Errorf("last-good cache holds %+v, want revision 5", cached)
	}
}

// A configuration that does not parse or does not validate must leave the
// gateway running what it was running: a bad deploy must not take a line down.
func TestRejectsInvalidKeepsCurrent(t *testing.T) {
	s := settings(t)
	current := mustParse(t, secureConfig())

	for _, tc := range []struct {
		name    string
		payload []byte
	}{
		{"malformed json", []byte(`{"revision":`)},
		{"unknown field", desired(t, 9, func(doc map[string]any) { doc["gatway_id"] = "gw1" })},
		{"foreign gateway", desired(t, 9, func(doc map[string]any) { doc["gateway_id"] = "gw2" })},
		{"unencrypted without the opt-in", desired(t, 9, func(doc map[string]any) {
			o := opcuaOf(t, doc)
			o["security_policy"] = "None"
			o["security_mode"] = "None"
		})},
	} {
		t.Run(tc.name, func(t *testing.T) {
			applyCalled := false
			next, report := HandleDesired(tc.payload, current, s,
				func(*contracts.GatewayConfig) error { applyCalled = true; return nil })

			checkReport(t, report)
			if report.Status != contracts.ConfigReportedStatusRejected {
				t.Errorf("status = %q, want rejected", report.Status)
			}
			if report.Error == nil || *report.Error == "" {
				t.Error("a rejected report must say why")
			}
			if next != current {
				t.Error("a rejected configuration must leave the current one in place")
			}
			if applyCalled {
				t.Error("apply must not be called for a rejected configuration")
			}
		})
	}
}

// A rejected payload that cannot even be parsed has no revision of its own, so
// the report has to carry something valid. It reports the revision the gateway
// is running, which is what an operator needs to see alongside the error.
func TestRejectedUnparseablePayloadStillReportsValidly(t *testing.T) {
	s := settings(t)
	current := mustParse(t, secureConfig())

	_, report := HandleDesired([]byte("not json at all"), current, s, applied)

	checkReport(t, report)
	if report.Revision != current.Revision {
		t.Errorf("report revision = %d, want the running revision %d",
			report.Revision, current.Revision)
	}
}

// A retained desired message is delivered again on every reconnect. Re-applying
// it would restart every source for nothing, so a revision at or below the one
// running is ignored silently.
func TestIgnoresOldRevision(t *testing.T) {
	s := settings(t)
	current := mustParse(t, desired(t, 7, nil))

	for _, revision := range []int{1, 6, 7} {
		t.Run(fmt.Sprint(revision), func(t *testing.T) {
			applyCalled := false
			next, report := HandleDesired(desired(t, revision, nil), current, s,
				func(*contracts.GatewayConfig) error { applyCalled = true; return nil })

			if next != current {
				t.Error("an old revision must leave the current configuration in place")
			}
			if applyCalled {
				t.Error("apply must not be called for an old revision")
			}
			if report.Status != "" {
				t.Errorf("an old revision must not be reported, got status %q", report.Status)
			}
		})
	}
}

// Taking the last device away is a configuration like any other, and it has to
// be cached, or a restart would bring the device back.
func TestAppliesAConfigurationWithNothingToRead(t *testing.T) {
	s := settings(t)
	current := mustParse(t, desired(t, 7, nil))
	payload := desired(t, 8, func(doc map[string]any) { doc["sources"] = []any{} })

	next, report := HandleDesired(payload, current, s, applied)

	checkReport(t, report)
	if report.Status != contracts.ConfigReportedStatusApplied {
		t.Fatalf("status = %q, want applied (error: %v)", report.Status, report.Error)
	}
	if next == nil || next.Revision != 8 || len(next.Sources) != 0 {
		t.Errorf("next = %+v, want revision 8 with no sources", next)
	}
	cached, err := LoadLastGood(s.DataDir)
	if err != nil {
		t.Fatalf("LoadLastGood: %v", err)
	}
	if cached == nil || cached.Revision != 8 {
		t.Errorf("last-good cache holds %+v, want revision 8", cached)
	}
}

func TestAppliesNewerRevision(t *testing.T) {
	s := settings(t)
	current := mustParse(t, desired(t, 7, nil))

	next, report := HandleDesired(desired(t, 8, nil), current, s, applied)

	checkReport(t, report)
	if report.Status != contracts.ConfigReportedStatusApplied {
		t.Fatalf("status = %q, want applied", report.Status)
	}
	if next == nil || next.Revision != 8 {
		t.Errorf("next = %+v, want revision 8", next)
	}
}

// A configuration that is valid but cannot be brought up -- an endpoint that
// does not answer, say -- must leave the gateway running the previous one, and
// must not become the last-good cache.
func TestFailedApplyKeepsCurrent(t *testing.T) {
	s := settings(t)
	current := mustParse(t, desired(t, 3, nil))
	if err := SaveLastGood(s.DataDir, current); err != nil {
		t.Fatalf("seed the cache: %v", err)
	}

	next, report := HandleDesired(desired(t, 4, nil), current, s,
		func(*contracts.GatewayConfig) error { return errors.New("endpoint unreachable") })

	checkReport(t, report)
	if report.Status != contracts.ConfigReportedStatusFailed {
		t.Fatalf("status = %q, want failed", report.Status)
	}
	if report.Error == nil || !strings.Contains(*report.Error, "endpoint unreachable") {
		t.Errorf("report should carry the apply error, got %v", report.Error)
	}
	if report.Revision != 4 {
		t.Errorf("report revision = %d, want the attempted 4", report.Revision)
	}
	if next != current {
		t.Error("a failed apply must leave the current configuration in place")
	}

	cached, err := LoadLastGood(s.DataDir)
	if err != nil {
		t.Fatalf("LoadLastGood: %v", err)
	}
	if cached == nil || cached.Revision != 3 {
		t.Errorf("last-good cache holds %+v, want the previous revision 3", cached)
	}
}

// Saving the cache is what makes a restart during an outage possible, so a
// failure to save must be reported rather than leaving the gateway believing
// it is safe.
func TestAppliedButUnsavableIsReportedFailed(t *testing.T) {
	s := settings(t)
	// A data dir that cannot be written to.
	blocked := filepath.Join(s.DataDir, "blocked")
	if err := os.WriteFile(blocked, []byte("not a directory"), 0o600); err != nil {
		t.Fatalf("create the blocker: %v", err)
	}
	s.DataDir = filepath.Join(blocked, "inside")

	_, report := HandleDesired(desired(t, 2, nil), nil, s, applied)

	checkReport(t, report)
	if report.Status == contracts.ConfigReportedStatusApplied {
		t.Error("a configuration whose cache could not be saved must not report applied")
	}
	if report.Error == nil || *report.Error == "" {
		t.Error("the report must say why")
	}
}
