// Package egress sends part of the tree to other systems: another MQTT broker,
// a webhook, a PostgreSQL database.
//
// Each route has a queue of its own on disk. A message is acknowledged to our
// broker once it is in the queue of every route that wants it, and leaves the
// queue once the destination has accepted it, so an outage on either side
// loses nothing and one destination's trouble does not hold back another.
package egress

import (
	"encoding/json"
	"fmt"

	"uns/gateway/internal/config"
	"uns/gateway/internal/contracts"
)

// Document is how egress's configuration is read, checked and kept.
func Document(dir, site string) config.Document[contracts.EgressConfig] {
	return config.Document[contracts.EgressConfig]{
		Dir:      dir,
		Parse:    parse,
		Check:    func(c *contracts.EgressConfig) error { return contracts.ValidateEgress(*c, site) },
		Revision: func(c *contracts.EgressConfig) int { return c.Revision },
	}
}

func parse(b []byte) (*contracts.EgressConfig, error) {
	if err := contracts.ValidateBytes("egress-config", b); err != nil {
		return nil, fmt.Errorf("desired configuration: %w", err)
	}
	var c contracts.EgressConfig
	if err := json.Unmarshal(b, &c); err != nil {
		return nil, fmt.Errorf("desired configuration: %w", err)
	}
	return &c, nil
}
