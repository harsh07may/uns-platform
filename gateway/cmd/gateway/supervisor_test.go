package main

import (
	"context"
	"testing"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
	"uns/gateway/internal/source"
)

// configFor builds a configuration whose single source points at a port
// nothing answers on, so its sources can never come up.
func configFor(revision int) *contracts.GatewayConfig {
	return &contracts.GatewayConfig{
		Revision:  revision,
		GatewayId: "gw1",
		Sources: []contracts.Source{{
			SourceId:       "plc1",
			Endpoint:       "opc.tcp://127.0.0.1:1",
			SecurityPolicy: contracts.SourceSecurityPolicyNone,
			SecurityMode:   contracts.SourceSecurityModeNone,
			Tags:           []string{"ns=2;s=Missing"},
		}},
	}
}

func newTestSupervisor(t *testing.T) *supervisor {
	t.Helper()
	samples := make(chan source.Sample, 1024)
	t.Cleanup(func() {
		// Drain whatever the sources managed to produce.
		for {
			select {
			case <-samples:
			default:
				return
			}
		}
	})
	return newSupervisor(
		bootstrap.Settings{GatewayID: "gw1", AllowInsecure: true},
		samples,
		newSourceStates(),
	)
}

// A configuration whose sources never come up must leave no configuration in
// effect.
//
// It used to leave itself in effect: start set running before waiting for the
// sources and never cleared it when the wait failed. The gateway then had a
// revision in effect with nothing running, and HandleDesired ignores any
// desired revision at or below the one in effect -- so the retained deploy
// message, which carries exactly that revision, was dropped on every
// reconnect. A gateway that restarted while its PLC was unreachable for more
// than connectWait collected nothing until somebody published a higher
// revision, and rolling back to an earlier one was impossible for the same
// reason.
func TestFailedApplyLeavesNoConfigurationInEffect(t *testing.T) {
	sup := newTestSupervisor(t)
	t.Cleanup(sup.Close)

	ctx, cancel := context.WithTimeout(context.Background(), 3*connectWait)
	defer cancel()

	if err := sup.Apply(ctx, configFor(7)); err == nil {
		t.Fatal("Apply should fail when no source can connect")
	}

	if got := sup.Running(); got != nil {
		t.Errorf("Running() is revision %d after a failed apply, want nil: the "+
			"gateway would ignore the retained deploy of that same revision",
			got.Revision)
	}
	if got := sup.Revision(); got != 0 {
		t.Errorf("Revision() = %d after a failed apply, want 0", got)
	}
}

// A failed apply must not disturb the configuration that was working.
func TestFailedApplyKeepsThePreviousRevisionInEffect(t *testing.T) {
	sup := newTestSupervisor(t)
	t.Cleanup(sup.Close)

	ctx, cancel := context.WithTimeout(context.Background(), 6*connectWait)
	defer cancel()

	// A configuration with no sources at all comes up trivially, which is
	// enough to establish "something is running".
	good := &contracts.GatewayConfig{Revision: 3, GatewayId: "gw1"}
	if err := sup.Apply(ctx, good); err != nil {
		t.Fatalf("a configuration with no sources should apply: %v", err)
	}

	if err := sup.Apply(ctx, configFor(4)); err == nil {
		t.Fatal("Apply should fail when no source can connect")
	}
	if got := sup.Revision(); got != 3 {
		t.Errorf("Revision() = %d after a failed apply, want 3: the working "+
			"revision must stay in effect", got)
	}
}

// The cached configuration must keep trying when its sources do not come up.
//
// This is the start-up case: a gateway restarting during a broker outage reads
// its last-good configuration from disk because nothing can tell it anything.
// Apply would roll that back after connectWait and leave the gateway idle with
// a configuration it knew was good -- collecting nothing while its PLC was
// perhaps still booting, and unable to be told anything because the broker was
// the thing that was down.
func TestCachedConfigurationKeepsTryingWhenSourcesAreDown(t *testing.T) {
	sup := newTestSupervisor(t)
	t.Cleanup(sup.Close)

	ctx, cancel := context.WithTimeout(context.Background(), 3*connectWait)
	defer cancel()

	cfg := configFor(9)
	err := sup.StartCached(ctx, cfg)
	if err == nil {
		t.Fatal("StartCached should report that the sources did not connect")
	}

	running := sup.Running()
	if running == nil {
		t.Fatal("the cached configuration must stay in effect so its sources " +
			"keep retrying")
	}
	if running.Revision != 9 {
		t.Errorf("Revision() = %d, want 9", running.Revision)
	}

	// The source is known and reporting itself down, which is what an
	// operator needs to see, rather than the source being absent entirely.
	states := sup.states.snapshot()
	if len(states) == 0 {
		t.Error("no source state reported; the sources were not left running")
	}
	for id, st := range states {
		if st.Connected {
			t.Errorf("source %s reports connected against a dead endpoint", id)
		}
	}
}

// A desired configuration arriving while init is still running must not be
// dropped.
//
// handle is called from paho's router as soon as the subscription made in
// OnConnectionUp delivers the retained message; init runs in main only after
// the publisher's connections are built and the cached configuration has been
// applied, which can be twenty seconds later. The two therefore overlap in
// every run. While the channel that signals readiness was created lazily by
// whichever of them got there first, both could allocate one: init closed its
// own and handle waited thirty seconds on an orphan before giving up on the
// only configuration message the gateway would receive until the next deploy.
//
// Run with -race, this fails on the unsynchronised field writes as well.
func TestDesiredConfigArrivingDuringInitIsNotDropped(t *testing.T) {
	for attempt := 0; attempt < 50; attempt++ {
		d := newDeployHandler()
		sup := newTestSupervisor(t)
		states := newSourceStates()

		handled := make(chan struct{})
		go func() {
			// Not a desired topic, so handle returns as soon as it is past the
			// readiness gate: what is under test is the gate itself.
			d.handle("some/other/topic", []byte("{}"))
			close(handled)
		}()

		d.init(context.Background(), nil,
			bootstrap.Settings{GatewayID: "gw1"}, sup, states)

		select {
		case <-handled:
		case <-time.After(5 * time.Second):
			t.Fatalf("attempt %d: handle was still waiting to be released; a "+
				"retained desired configuration would have been dropped", attempt)
		}
		sup.Close()
	}
}
