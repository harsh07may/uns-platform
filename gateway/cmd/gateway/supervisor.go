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

	// cancel and wg are recorded now so stop can take these sources down, but
	// the configuration is not in effect until its sources are up. Recording
	// it as running before the wait left a gateway whose sources had just been
	// cancelled still reporting that revision in effect -- and HandleDesired
	// ignores a desired revision at or below the one in effect, so the
	// retained deploy carrying exactly that revision was dropped on every
	// reconnect, and rolling back to an earlier one was impossible too.
	s.mu.Lock()
	s.cancel, s.wg = cancel, wg
	s.mu.Unlock()

	if err := s.waitForSources(ctx, cfg); err != nil {
		s.stop()
		return err
	}

	s.mu.Lock()
	s.running = cfg
	s.mu.Unlock()
	return nil
}

// StartCached brings up the configuration read from disk at start-up and
// leaves its sources running even if they do not connect in time.
//
// Apply's contract is for a deploy: a configuration whose sources do not come
// up is rolled back, so one bad deploy cannot take a line down. The cached
// configuration is a different case. There is nothing to roll back to and
// nobody waiting for a report, and the reason it is being used at all is that
// the broker is unreachable -- so abandoning it after connectWait left the
// gateway idle with a configuration it knew was good, unable to be told
// anything, while its PLC was perhaps still booting. The source's own
// backoff is the retry; this just stops cancelling it.
func (s *supervisor) StartCached(ctx context.Context, cfg *contracts.GatewayConfig) error {
	if err := s.start(ctx, cfg); err == nil {
		return nil
	} else {
		s.mu.Lock()
		alreadyStopped := s.cancel == nil
		s.mu.Unlock()
		if alreadyStopped {
			// start cancelled the sources on its way out; bring them back and
			// leave them to keep trying.
			if again := s.startWithoutWaiting(ctx, cfg); again != nil {
				return again
			}
		}
		return err
	}
}

// startWithoutWaiting runs cfg's sources and records it as in effect without
// waiting for them to connect.
func (s *supervisor) startWithoutWaiting(ctx context.Context, cfg *contracts.GatewayConfig) error {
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
	// No sources running means no configuration in effect. Leaving a revision
	// behind here is what made a failed apply unrescuable.
	s.running, s.cancel, s.wg = nil, nil, nil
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
