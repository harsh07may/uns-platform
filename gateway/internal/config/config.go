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
	// The shape rules the schema may not express: exactly one settings object
	// and it must match `protocol`, an MQTT filter that cannot reach this
	// platform's own namespaces, Modbus tags that fit their address space.
	// They run on the decoded struct, after the defaults have been applied,
	// because that is the configuration the drivers will actually see.
	if err := contracts.ValidateConfig(c); err != nil {
		return nil, fmt.Errorf("desired configuration: %w", err)
	}
	return &c, nil
}

// Validate checks a parsed configuration against this gateway's own settings
// and its environment. These are the rules a schema cannot express, and that
// contracts.ValidateConfig cannot either, because they depend on who is
// reading the configuration and on what is set around it.
func Validate(c *contracts.GatewayConfig, s bootstrap.Settings) error {
	if c == nil {
		return errors.New("no configuration")
	}
	if string(c.GatewayId) != s.GatewayID {
		return fmt.Errorf("configuration is for gateway %q, but this gateway is %q",
			c.GatewayId, s.GatewayID)
	}

	for i := range c.Sources {
		src := &c.Sources[i]
		if err := validateSource(src, s); err != nil {
			return fmt.Errorf("source %q: %w", src.SourceId, err)
		}
	}
	return nil
}

// validateSource checks one source against the environment. It dispatches on
// protocol: the settings object `protocol` names is the only one present, a
// pairing contracts.ValidateSource has already enforced, so a nil pointer here
// would mean Parse was skipped.
func validateSource(src *contracts.Source, s bootstrap.Settings) error {
	switch src.Protocol {
	case contracts.SourceProtocolOpcua:
		if src.Opcua == nil {
			return errors.New("protocol is opcua but no opcua settings are present")
		}
		o := src.Opcua
		// Either half being None drops protection, so check them together
		// rather than letting a mixed pair pass whichever branch it is not
		// caught by.
		insecure := o.SecurityPolicy == contracts.OpcuaSettingsSecurityPolicyNone ||
			o.SecurityMode == contracts.OpcuaSettingsSecurityModeNone
		if insecure && !s.AllowInsecure && !o.AllowUnencrypted {
			return fmt.Errorf(
				"security_policy %q with security_mode %q is unencrypted, and "+
					"nobody has accepted that for this device",
				o.SecurityPolicy, o.SecurityMode)
		}
		return credentials(o.Username, o.PasswordSealed, o.PasswordEnv)

	case contracts.SourceProtocolMqtt:
		if src.Mqtt == nil {
			return errors.New("protocol is mqtt but no mqtt settings are present")
		}
		m := src.Mqtt
		// mqtt:// to a foreign broker is as unencrypted as OPC UA None, and
		// the same switch governs it.
		if strings.HasPrefix(m.Broker, "mqtt://") && !s.AllowInsecure && !m.AllowUnencrypted {
			return fmt.Errorf(
				"broker %q is unencrypted, and nobody has accepted that for it", m.Broker)
		}
		return credentials(m.Username, m.PasswordSealed, m.PasswordEnv)

	case contracts.SourceProtocolModbusTcp:
		if src.ModbusTcp == nil {
			return errors.New("protocol is modbus_tcp but no modbus_tcp settings are present")
		}
		// Modbus TCP has no authentication and no encryption anywhere in the
		// protocol, so there is nothing here to check and nothing a gateway
		// setting could soften. Deliberately not gated on AllowInsecure: that
		// would refuse the only form the protocol has.
		return nil
	}
	return fmt.Errorf("unknown protocol %q", src.Protocol)
}

// credentials checks the username/password pair the two authenticating
// protocols share. Whether the password can be had is not asked here: the
// driver finds out when it connects, and then only that device is down. A
// configuration is refused whole.
func credentials(username, sealed, passwordEnv *string) error {
	if (sealed != nil || passwordEnv != nil) && (username == nil || strings.TrimSpace(*username) == "") {
		return errors.New("there is a password but no username")
	}
	return nil
}

// LoadLastGood reads the gateway's cached configuration. See Document.Load.
func LoadLastGood(dataDir string) (*contracts.GatewayConfig, error) {
	return Document[contracts.GatewayConfig]{Dir: dataDir, Parse: Parse}.Load()
}

// Load reads the cached configuration, returning (nil, nil) when there is
// none. A cache that exists but does not parse is an error: treating it as
// absent would leave the program idle and silent about why.
func (d Document[C]) Load() (*C, error) {
	path := filepath.Join(d.Dir, lastGoodName)
	b, err := os.ReadFile(path)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil, nil
		}
		return nil, fmt.Errorf("read %s: %w", path, err)
	}
	c, err := d.Parse(b)
	if err != nil {
		return nil, fmt.Errorf("cached configuration %s: %w", path, err)
	}
	return c, nil
}

// SaveLastGood caches the gateway's configuration. See save.
func SaveLastGood(dataDir string, c *contracts.GatewayConfig) error {
	return save(dataDir, c)
}

// save writes a configuration to the cache atomically: into a temp file in the
// same directory, fsynced, then renamed over the old one. A crash at any point
// leaves either the previous configuration or the new one, never a partial
// file.
func save[C any](dataDir string, c *C) error {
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
