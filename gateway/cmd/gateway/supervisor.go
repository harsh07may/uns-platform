package main

import (
	"context"
	"fmt"
	"log/slog"
	"reflect"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
	"uns/gateway/internal/health"
	"uns/gateway/internal/modbus"
	"uns/gateway/internal/mqttin"
	"uns/gateway/internal/source"
)

// supervisor owns the running sources, and treats them one by one. Applying a
// configuration starts, restarts or stops only the sources it changes, and a
// source whose device does not answer keeps trying without holding back the
// rest: one runtime reads many devices, and one of them being switched off is
// an ordinary day. Which are connected is health's to say.
type supervisor struct {
	settings bootstrap.Settings
	drivers  driver.Registry
	samples  chan<- source.Sample
	states   *sourceStates

	// running is read by health while a change is being made, and must not
	// wait for a device that is slow to let go.
	running atomic.Pointer[contracts.GatewayConfig]

	mu      sync.Mutex // one change at a time; guards sources
	sources map[string]*runningSource
}

// runningSource is one source being read, and what is needed to stop it.
type runningSource struct {
	config contracts.Source
	cancel context.CancelFunc
	done   chan struct{}
}

func newSupervisor(
	settings bootstrap.Settings,
	samples chan<- source.Sample,
	states *sourceStates,
) *supervisor {
	// The protocols this binary can collect from. A protocol in the schema's
	// enum but absent here is refused by resolve, loudly, rather than started
	// as a source that reports nothing.
	drivers := driver.Registry{}
	drivers.Register(source.Driver{AllowInsecure: settings.AllowInsecure, Passwords: settings.PasswordKey})
	// Modbus TCP has no authentication and no encryption anywhere in the
	// protocol, so AllowInsecure has nothing to say about it: gating it on
	// that switch would refuse the only form the protocol has.
	drivers.Register(modbus.Driver{})
	// A foreign broker reached over mqtt:// sends the username and password in
	// the CONNECT packet, which is as unencrypted as OPC UA None -- so this
	// driver asks the same switch the OPC UA one does.
	drivers.Register(mqttin.Driver{AllowInsecure: settings.AllowInsecure, Passwords: settings.PasswordKey})

	return &supervisor{
		settings: settings,
		drivers:  drivers,
		samples:  samples,
		states:   states,
		sources:  make(map[string]*runningSource),
	}
}

// resolve pairs every source with the driver that will run it, before any of
// them is started.
//
// All of them or none. A configuration naming a protocol this binary has no
// driver for is refused whole, and what is running is left alone. A device
// that is off reports itself down; a source with no driver would report
// nothing at all, and nobody would know it was not being read.
func (s *supervisor) resolve(cfg *contracts.GatewayConfig) ([]driver.Driver, error) {
	out := make([]driver.Driver, len(cfg.Sources))
	for i := range cfg.Sources {
		d, err := s.drivers.For(string(cfg.Sources[i].Protocol))
		if err != nil {
			return nil, fmt.Errorf("source %s: %w", cfg.Sources[i].SourceId, err)
		}
		out[i] = d
	}
	return out, nil
}

// Running is the configuration currently in effect, or nil when none is.
func (s *supervisor) Running() *contracts.GatewayConfig {
	return s.running.Load()
}

// Revision is the revision in effect, or 0 when no configuration is.
func (s *supervisor) Revision() int {
	if c := s.Running(); c != nil {
		return c.Revision
	}
	return 0
}

// Apply makes cfg the configuration in effect. It does not wait for devices to
// answer, and the only error is a configuration this gateway cannot run.
func (s *supervisor) Apply(ctx context.Context, cfg *contracts.GatewayConfig) error {
	drivers, err := s.resolve(cfg)
	if err != nil {
		return err
	}

	s.mu.Lock()
	defer s.mu.Unlock()

	wanted := make(map[string]contracts.Source, len(cfg.Sources))
	for _, src := range cfg.Sources {
		wanted[src.SourceId] = src
	}
	s.stop(func(r *runningSource) bool {
		src, keep := wanted[r.config.SourceId]
		return !keep || !reflect.DeepEqual(src, r.config)
	})
	for i, src := range cfg.Sources {
		if _, running := s.sources[src.SourceId]; !running {
			s.start(ctx, src, drivers[i])
		}
	}
	s.running.Store(cfg)
	return nil
}

// start reads src until it is stopped or ctx is done. The caller holds s.mu.
func (s *supervisor) start(ctx context.Context, src contracts.Source, d driver.Driver) {
	ctx, cancel := context.WithCancel(ctx)
	r := &runningSource{config: src, cancel: cancel, done: make(chan struct{})}
	s.sources[src.SourceId] = r

	// Down until it says otherwise, so a device that has never answered is
	// reported rather than missing.
	s.states.set(src.SourceId, false, "", time.Now())
	go func() {
		defer close(r.done)
		if err := d.Run(ctx, src, s.samples, s.states.set); err != nil {
			s.states.set(src.SourceId, false, err.Error(), time.Now())
			slog.Error("source stopped",
				"source_id", src.SourceId, "protocol", d.Protocol(), "error", err)
		}
	}()
}

// stop ends the sources that match and waits for them, so that none is started
// again while its old session is still publishing. The caller holds s.mu.
func (s *supervisor) stop(match func(*runningSource) bool) {
	var stopping []*runningSource
	for id, r := range s.sources {
		if match(r) {
			r.cancel()
			stopping = append(stopping, r)
			delete(s.sources, id)
		}
	}
	for _, r := range stopping {
		<-r.done
	}
}

// Close stops the sources and forgets the configuration.
func (s *supervisor) Close() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.stop(func(*runningSource) bool { return true })
	s.running.Store(nil)
}

// sourceStates tracks what health reports about each source.
type sourceStates struct {
	mu sync.Mutex
	by map[string]health.SourceState
}

func newSourceStates() *sourceStates {
	return &sourceStates{by: make(map[string]health.SourceState)}
}

func (s *sourceStates) set(sourceID string, connected bool, reason string, at time.Time) {
	// The device's page names the source already.
	reason = strings.TrimPrefix(reason, "source "+sourceID+": ")
	if long := []rune(reason); len(long) > longestReason {
		reason = string(long[:longestReason])
	}

	s.mu.Lock()
	defer s.mu.Unlock()
	now, known := s.by[sourceID]
	// Only move `Since` when the state actually changes, so health reports how
	// long a source has been in its current state rather than when it was last
	// looked at.
	if !known || now.Connected != connected {
		s.by[sourceID] = health.SourceState{
			Connected: connected, Since: at.UTC(), Error: reason, LastValue: now.LastValue,
		}
		return
	}
	// The last attempt says most about what is wrong now. One that says
	// nothing does not take away what is known.
	if reason != "" {
		now.Error = reason
		s.by[sourceID] = now
	}
}

// saw notes that a source sent something.
func (s *sourceStates) saw(sourceID string, at time.Time) {
	s.mu.Lock()
	defer s.mu.Unlock()
	// One that was removed may still have samples on their way.
	if now, known := s.by[sourceID]; known {
		now.LastValue = at.UTC()
		s.by[sourceID] = now
	}
}

// longestReason is the health schema's limit, in characters.
const longestReason = 300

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

// Drivers is the set of protocols this gateway can speak.
//
// Exposed for discovery, which dispatches on protocol exactly as the
// supervisor does and must agree with it: a protocol that can be collected
// from should be browsable, and one that cannot be collected from must not be
// offered as browsable. Two registries would let those drift.
func (s *supervisor) Drivers() driver.Registry {
	return s.drivers
}
