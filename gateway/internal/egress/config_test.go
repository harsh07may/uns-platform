package egress

import (
	"strings"
	"testing"

	"uns/gateway/internal/contracts"
)

const oneRouteOff = `{"revision":3,
	"destinations":[{"key":"d1","kind":"webhook","webhook":{"url":"https://a.example.com"}}],
	"routes":[{"key":"r1","destination":"d1","filter":"plant-1/#","format":"flat","batch_size":1,"interval_ms":0,"enabled":false}]}`

// A restart runs what was cached, so whatever Go leaves out when it writes the
// document would come back as something else: an off route would be on.
func TestARestartRunsWhatRanBefore(t *testing.T) {
	d := Document(t.TempDir(), "plant-1")
	ran, report := d.Handle([]byte(oneRouteOff), nil, func(*contracts.EgressConfig) error { return nil })
	if report.Status != contracts.ConfigReportedStatusApplied || report.Revision != 3 {
		t.Fatalf("reported %+v", report)
	}
	again, err := d.Load()
	if err != nil || again == nil {
		t.Fatalf("load: %v %v", again, err)
	}
	if len(again.Routes) != 1 || again.Routes[0] != ran.Routes[0] || again.Routes[0].Enabled || again.Routes[0].IntervalMs != 0 {
		t.Errorf("ran %+v, and after a restart %+v", ran.Routes, again.Routes)
	}
}

func TestAConfigurationThatIsNotValidIsNotApplied(t *testing.T) {
	d := Document(t.TempDir(), "another-site")
	ran, report := d.Handle([]byte(oneRouteOff), nil, func(*contracts.EgressConfig) error {
		t.Error("applied")
		return nil
	})
	if ran != nil || report.Status != contracts.ConfigReportedStatusRejected || report.Error == nil ||
		!strings.Contains(*report.Error, "not below another-site") {
		t.Errorf("ran %v, reported %+v", ran, report)
	}
}
