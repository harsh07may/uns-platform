package egress

import (
	"encoding/json"
	"fmt"
	"sync"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/health"
)

// Service runs the routes of one configuration.
type Service struct {
	mu      sync.Mutex
	running *contracts.EgressConfig
}

// Apply makes c the configuration that runs.
func (s *Service) Apply(c *contracts.EgressConfig) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.running = c
	return nil
}

// Health is what is published about it.
func (s *Service) Health() ([]byte, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	revision := 0
	if s.running != nil {
		revision = s.running.Revision
	}
	return json.Marshal(contracts.Health{
		Status:         contracts.HealthStatusOnline,
		Ts:             time.Now().UTC(),
		Version:        health.Version,
		ConfigRevision: &revision,
	})
}

// State changes when there is something to say before the next report is due.
func (s *Service) State() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.running == nil {
		return ""
	}
	return fmt.Sprint(s.running.Revision)
}
