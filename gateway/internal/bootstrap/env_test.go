package bootstrap

import (
	"strings"
	"testing"
)

// setComplete puts a full, valid set of bootstrap variables in the
// environment, so a test can remove or change exactly the one it is about.
func setComplete(t *testing.T) {
	t.Helper()
	t.Setenv("GW_ID", "gw1")
	t.Setenv("GW_MQTT_URL", "mqtts://localhost:8883")
	t.Setenv("GW_CA", "/certs/ca.crt")
	t.Setenv("GW_CERT", "/certs/gw1.crt")
	t.Setenv("GW_KEY", "/certs/gw1.key")
	t.Setenv("GW_DATA_DIR", "/var/lib/uns-gateway")
	t.Setenv("GW_METRICS_ADDR", "")
	t.Setenv("GW_ALLOW_INSECURE", "")
}

func TestFromEnvRequiresIdentity(t *testing.T) {
	setComplete(t)
	t.Setenv("GW_ID", "")

	_, err := FromEnv()
	if err == nil {
		t.Fatal("a gateway with no GW_ID must not start")
	}
	if !strings.Contains(err.Error(), "GW_ID") {
		t.Errorf("error should name the missing variable, got: %v", err)
	}
}

func TestFromEnvRequiresEveryConnectionSetting(t *testing.T) {
	for _, name := range []string{"GW_MQTT_URL", "GW_CA", "GW_CERT", "GW_KEY", "GW_DATA_DIR"} {
		t.Run(name, func(t *testing.T) {
			setComplete(t)
			t.Setenv(name, "")

			_, err := FromEnv()
			if err == nil {
				t.Fatalf("a gateway with no %s must not start", name)
			}
			if !strings.Contains(err.Error(), name) {
				t.Errorf("error should name %s, got: %v", name, err)
			}
		})
	}
}

func TestFromEnvReadsEverySetting(t *testing.T) {
	setComplete(t)
	t.Setenv("GW_METRICS_ADDR", ":9999")
	t.Setenv("GW_ALLOW_INSECURE", "1")

	got, err := FromEnv()
	if err != nil {
		t.Fatalf("FromEnv: %v", err)
	}
	want := Settings{
		GatewayID:     "gw1",
		MQTTURL:       "mqtts://localhost:8883",
		CAFile:        "/certs/ca.crt",
		CertFile:      "/certs/gw1.crt",
		KeyFile:       "/certs/gw1.key",
		DataDir:       "/var/lib/uns-gateway",
		MetricsAddr:   ":9999",
		AllowInsecure: true,
	}
	if got != want {
		t.Errorf("FromEnv() = %+v, want %+v", got, want)
	}
}

func TestFromEnvDefaultsMetricsAddr(t *testing.T) {
	setComplete(t)

	got, err := FromEnv()
	if err != nil {
		t.Fatalf("FromEnv: %v", err)
	}
	if got.MetricsAddr != ":9101" {
		t.Errorf("MetricsAddr = %q, want the default %q", got.MetricsAddr, ":9101")
	}
}

// GW_ALLOW_INSECURE drops OPC UA encryption, so it must take only an explicit
// affirmative. A typo has to read as off, never as on.
func TestFromEnvAllowInsecureNeedsAnExplicitYes(t *testing.T) {
	for _, tc := range []struct {
		value string
		want  bool
	}{
		{"", false},
		{"0", false},
		{"false", false},
		{"no", false},
		{"maybe", false},
		{"1", true},
		{"true", true},
		{"TRUE", true},
		{"yes", true},
	} {
		t.Run("value="+tc.value, func(t *testing.T) {
			setComplete(t)
			t.Setenv("GW_ALLOW_INSECURE", tc.value)

			got, err := FromEnv()
			if err != nil {
				t.Fatalf("FromEnv: %v", err)
			}
			if got.AllowInsecure != tc.want {
				t.Errorf("GW_ALLOW_INSECURE=%q gave AllowInsecure=%v, want %v",
					tc.value, got.AllowInsecure, tc.want)
			}
		})
	}
}
