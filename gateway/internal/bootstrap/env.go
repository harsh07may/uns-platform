// Package bootstrap reads the settings a gateway needs before it can reach
// the broker: its identity, where the broker is, and which certificates to
// present. These come from the environment and never from a file, because the
// product configuration arrives over MQTT and cannot be read until the broker
// connection exists.
package bootstrap

import (
	"fmt"
	"os"
	"strings"

	"uns/gateway/internal/seal"
)

// Settings are the bootstrap settings, all of them fixed for the lifetime of
// the process.
type Settings struct {
	GatewayID   string
	MQTTURL     string
	CAFile      string
	CertFile    string
	KeyFile     string
	DataDir     string
	MetricsAddr string

	// AllowInsecure permits OPC UA security policy and mode None, for test and
	// development only. Off unless the environment says otherwise explicitly.
	AllowInsecure bool

	// PasswordKey opens the device passwords people type into the console.
	PasswordKey seal.Key
}

const (
	defaultMetricsAddr = ":9101"
	defaultPasswordKey = "/secrets/password-key"
)

// FromEnv reads the bootstrap settings. Every connection setting is required:
// a gateway with a missing certificate path or broker URL cannot do anything
// useful, and failing at start names the variable rather than leaving an
// operator to read a TLS error.
func FromEnv() (Settings, error) {
	s := Settings{
		GatewayID:     os.Getenv("GW_ID"),
		MQTTURL:       os.Getenv("GW_MQTT_URL"),
		CAFile:        os.Getenv("GW_CA"),
		CertFile:      os.Getenv("GW_CERT"),
		KeyFile:       os.Getenv("GW_KEY"),
		DataDir:       os.Getenv("GW_DATA_DIR"),
		MetricsAddr:   os.Getenv("GW_METRICS_ADDR"),
		AllowInsecure: truthy(os.Getenv("GW_ALLOW_INSECURE")),
	}

	var missing []string
	for _, required := range []struct {
		name  string
		value string
	}{
		{"GW_ID", s.GatewayID},
		{"GW_MQTT_URL", s.MQTTURL},
		{"GW_CA", s.CAFile},
		{"GW_CERT", s.CertFile},
		{"GW_KEY", s.KeyFile},
		{"GW_DATA_DIR", s.DataDir},
	} {
		if strings.TrimSpace(required.value) == "" {
			missing = append(missing, required.name)
		}
	}
	if len(missing) > 0 {
		return Settings{}, fmt.Errorf("missing required environment variables: %s",
			strings.Join(missing, ", "))
	}

	if s.MetricsAddr == "" {
		s.MetricsAddr = defaultMetricsAddr
	}
	path := os.Getenv("GW_PASSWORD_KEY")
	if path == "" {
		path = defaultPasswordKey
	}
	key, err := seal.Load(path)
	if err != nil {
		return Settings{}, err
	}
	s.PasswordKey = key
	return s, nil
}

// truthy reports whether an environment variable says yes. Anything else,
// including a typo, reads as no: this gates OPC UA encryption, so the unsafe
// setting needs an explicit affirmative rather than merely a non-empty value.
func truthy(v string) bool {
	switch strings.ToLower(strings.TrimSpace(v)) {
	case "1", "true", "yes", "on":
		return true
	default:
		return false
	}
}
