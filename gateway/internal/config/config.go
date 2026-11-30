// Package config parses, validates and caches the product configuration a
// gateway runs. Configuration arrives only over config/<gateway-id>/desired;
// the file in the data directory is a last-good cache so a gateway that
// restarts while the broker is unreachable still knows what to subscribe to.
// It is never hand-edited.
package config

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
)

// lastGoodName is the cache file. The temp file written during a save is this
// name plus ".tmp", and LoadLastGood ignores it: a crash mid-write must not
// leave something the gateway would read as configuration.
const lastGoodName = "config.last-good.json"

// Parse validates a desired-configuration payload against the schema and
// decodes it into the generated type.
//
// Both steps matter. The schema catches what the generated decoder does not,
// including unknown fields and duplicated tags; the decoder applies the
// schema's declared defaults, which is where sampling_interval_ms and
// queue_size come from when a configuration leaves them out.
func Parse(b []byte) (*contracts.GatewayConfig, error) {
	if err := contracts.ValidateBytes("gateway-config", b); err != nil {
		return nil, fmt.Errorf("desired configuration: %w", err)
	}
	var c contracts.GatewayConfig
	if err := json.Unmarshal(b, &c); err != nil {
		return nil, fmt.Errorf("desired configuration: %w", err)
	}
	return &c, nil
}

// Validate checks a parsed configuration against this gateway's own settings
// and its environment. These are the rules a schema cannot express, because
// they depend on who is reading the configuration and on what is set around
// it.
func Validate(c *contracts.GatewayConfig, s bootstrap.Settings) error {
	if c == nil {
		return errors.New("no configuration")
	}
	if string(c.GatewayId) != s.GatewayID {
		return fmt.Errorf("configuration is for gateway %q, but this gateway is %q",
			c.GatewayId, s.GatewayID)
	}
	if len(c.Sources) == 0 {
		return errors.New("configuration has no sources")
	}

	seen := make(map[string]struct{}, len(c.Sources))
	for i := range c.Sources {
		src := &c.Sources[i]
		id := string(src.SourceId)
		if _, dup := seen[id]; dup {
			return fmt.Errorf("source_id %q appears more than once", id)
		}
		seen[id] = struct{}{}

		if err := validateSource(src, s); err != nil {
			return fmt.Errorf("source %q: %w", id, err)
		}
	}
	return nil
}

func validateSource(src *contracts.Source, s bootstrap.Settings) error {
	// Either half being None drops protection, so check them together rather
	// than letting a mixed pair pass whichever branch it is not caught by.
	insecure := src.SecurityPolicy == contracts.SourceSecurityPolicyNone ||
		src.SecurityMode == contracts.SourceSecurityModeNone
	if insecure && !s.AllowInsecure {
		return fmt.Errorf(
			"security_policy %q with security_mode %q is unencrypted; "+
				"set GW_ALLOW_INSECURE=1 to allow it in test and development",
			src.SecurityPolicy, src.SecurityMode)
	}

	// The password lives in the environment, never in configuration. Checking
	// it here means a bad revision is reported rejected once, instead of the
	// source failing to connect over and over.
	if src.PasswordEnv != nil && strings.TrimSpace(*src.PasswordEnv) != "" {
		name := *src.PasswordEnv
		if os.Getenv(name) == "" {
			return fmt.Errorf("password_env names %q, which is not set in this gateway's environment", name)
		}
		if src.Username == nil || strings.TrimSpace(*src.Username) == "" {
			return fmt.Errorf("password_env names %q but no username is configured", name)
		}
	}
	return nil
}

// LoadLastGood reads the cached configuration, returning (nil, nil) when there
// is none. A cache that exists but does not parse is an error: treating it as
// absent would leave the gateway idle and silent about why.
func LoadLastGood(dataDir string) (*contracts.GatewayConfig, error) {
	path := filepath.Join(dataDir, lastGoodName)
	b, err := os.ReadFile(path)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil, nil
		}
		return nil, fmt.Errorf("read %s: %w", path, err)
	}
	c, err := Parse(b)
	if err != nil {
		return nil, fmt.Errorf("cached configuration %s: %w", path, err)
	}
	return c, nil
}

// SaveLastGood writes the configuration to the cache atomically: into a temp
// file in the same directory, fsynced, then renamed over the old one. A crash
// at any point leaves either the previous configuration or the new one, never
// a partial file.
func SaveLastGood(dataDir string, c *contracts.GatewayConfig) error {
	if c == nil {
		return errors.New("no configuration to save")
	}
	if err := os.MkdirAll(dataDir, 0o700); err != nil {
		return fmt.Errorf("create %s: %w", dataDir, err)
	}

	b, err := json.Marshal(c)
	if err != nil {
		return fmt.Errorf("encode configuration: %w", err)
	}

	final := filepath.Join(dataDir, lastGoodName)
	tmp := final + ".tmp"
	f, err := os.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0o600)
	if err != nil {
		return fmt.Errorf("create %s: %w", tmp, err)
	}
	if _, err := f.Write(b); err != nil {
		f.Close()
		return fmt.Errorf("write %s: %w", tmp, err)
	}
	if err := f.Sync(); err != nil {
		f.Close()
		return fmt.Errorf("sync %s: %w", tmp, err)
	}
	if err := f.Close(); err != nil {
		return fmt.Errorf("close %s: %w", tmp, err)
	}
	if err := os.Rename(tmp, final); err != nil {
		return fmt.Errorf("rename %s to %s: %w", tmp, final, err)
	}

	// Without syncing the directory the rename itself can be lost in a power
	// cut, leaving the previous configuration in place.
	dir, err := os.Open(dataDir)
	if err != nil {
		return fmt.Errorf("open %s: %w", dataDir, err)
	}
	defer dir.Close()
	if err := dir.Sync(); err != nil {
		return fmt.Errorf("sync %s: %w", dataDir, err)
	}
	return nil
}
