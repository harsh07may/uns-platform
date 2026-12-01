package main

import (
	"context"
	"fmt"
	"log/slog"
	"sync"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
	"uns/gateway/internal/health"
	"uns/gateway/internal/source"
)

// connectWait is how long Apply gives a configuration's sources to come up
// before declaring the configuration unusable.
//
// It has to be longer than one connect attempt and short enough that an
// operator is not left waiting: a source that cannot reach its endpoint fails
// fast, and one that is merely slow gets a few retries.
const connectWait = 20 * time.Second

// supervisor owns the running sources. A configuration is applied by stopping
// the old set and starting the new one, and a configuration whose sources do
// not come up is rolled back, so a bad deploy cannot take a line down.
type supervisor struct {
	settings bootstrap.Settings
	samples  chan<- source.Sample
	states   *sourceStates

	mu      sync.Mutex
	running *contracts.GatewayConfig
	cancel  context.CancelFunc
	wg      *sync.WaitGroup
}

func newSupervisor(
	settings bootstrap.Settings,
	samples chan<- source.Sample,
	states *sourceStates,
) *supervisor {
	return &supervisor{settings: settings, samples: samples, states: states}
}

// Running is the configuration currently in effect, or nil when none is.
func (s *supervisor) Running() *contracts.GatewayConfig {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.running
}

// Revision is the revision in effect, or 0 when no configuration is.
func (s *supervisor) Revision() int {
	if c := s.Running(); c != nil {
		return c.Revision
	}
	return 0
}

// Apply brings up cfg's sources, rolling back to whatever was running if they
// do not connect.
func (s *supervisor) Apply(ctx context.Context, cfg *contracts.GatewayConfig) error {
	s.mu.Lock()
	previous := s.running
	s.mu.Unlock()

	if err := s.start(ctx, cfg); err == nil {
		return nil
	} else if previous == nil {
		return err
	} else {
		// Put back what was working. If that now fails too, say so plainly
		// rather than reporting the original error and leaving the gateway
		// quietly idle.
		applyErr := err
		if back := s.start(ctx, previous); back != nil {
			return fmt.Errorf("%w; and restoring revision %d also failed: %v",
				applyErr, previous.Revision, back)
		}
		slog.Warn("configuration could not be applied; previous revision restored",
			"attempted", cfg.Revision, "running", previous.Revision, "error", applyErr)
		return applyErr
	}
}

// start stops the current sources and runs cfg's, waiting for each to connect.
func (s *supervisor) start(ctx context.Context, cfg *contracts.GatewayConfig) error {
	s.stop()

	sourcesCtx, cancel := context.WithCancel(ctx)
	wg := &sync.WaitGroup{}

	for i := range cfg.Sources {
		src := cfg.Sources[i]
		wg.Add(1)
		go func() {
			defer wg.Done()
			if err := source.Run(sourcesCtx, src, s.settings.AllowInsecure,
				s.samples, s.states.set); err != nil {
				slog.Error("source stopped", "source_id", src.SourceId, "error", err)
			}
		}()
	}

	s.mu.Lock()
	s.running, s.cancel, s.wg = cfg, cancel, wg
	s.mu.Unlock()

	if err := s.waitForSources(ctx, cfg); err != nil {
		s.stop()
		return err
	}
	return nil
}

// waitForSources blocks until every source in cfg reports itself connected.
// Without this a configuration naming an endpoint that does not answer would
// be reported applied, and the gateway would sit retrying while an operator
// believed the deploy had worked.
func (s *supervisor) waitForSources(ctx context.Context, cfg *contracts.GatewayConfig) error {
	deadline := time.Now().Add(connectWait)
	for {
		missing := s.notConnected(cfg)
		if len(missing) == 0 {
			return nil
		}
		if time.Now().After(deadline) {
			return fmt.Errorf("sources did not connect within %s: %v", connectWait, missing)
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(200 * time.Millisecond):
		}
	}
}

func (s *supervisor) notConnected(cfg *contracts.GatewayConfig) []string {
	states := s.states.snapshot()
	var missing []string
	for i := range cfg.Sources {
		id := string(cfg.Sources[i].SourceId)
		if st, ok := states[id]; !ok || !st.Connected {
			missing = append(missing, id)
		}
	}
	return missing
}

// stop ends the running sources and waits for them, so the next set does not
// start while the old one is still publishing.
func (s *supervisor) stop() {
	s.mu.Lock()
	cancel, wg := s.cancel, s.wg
	s.cancel, s.wg = nil, nil
	s.mu.Unlock()

	if cancel != nil {
		cancel()
	}
	if wg != nil {
		wg.Wait()
	}
}

// Close stops the sources and forgets the configuration.
func (s *supervisor) Close() {
	s.stop()
	s.mu.Lock()
	s.running = nil
	s.mu.Unlock()
}

// sourceStates tracks what health reports about each source.
type sourceStates struct {
	mu sync.Mutex
	by map[string]health.SourceState
}

func newSourceStates() *sourceStates {
	return &sourceStates{by: make(map[string]health.SourceState)}
}

func (s *sourceStates) set(sourceID string, connected bool, at time.Time) {
	s.mu.Lock()
	defer s.mu.Unlock()
	// Only move `Since` when the state actually changes, so health reports how
	// long a source has been in its current state rather than when it was last
	// looked at.
	if existing, ok := s.by[sourceID]; ok && existing.Connected == connected {
		return
	}
	s.by[sourceID] = health.SourceState{Connected: connected, Since: at.UTC()}
}

// forget drops sources that are no longer configured, so health does not keep
// reporting a source a deploy removed.
func (s *sourceStates) forget(keep map[string]bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for id := range s.by {
		if !keep[id] {
			delete(s.by, id)
		}
	}
}

func (s *sourceStates) snapshot() map[string]health.SourceState {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make(map[string]health.SourceState, len(s.by))
	for id, st := range s.by {
		out[id] = st
	}
	return out
}
