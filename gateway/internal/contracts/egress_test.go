package contracts

import (
	"strings"
	"testing"
)

func TestWhatASchemaCannotSayAboutSending(t *testing.T) {
	web := func(key, url string) Destination {
		return Destination{Key: key, Kind: DestinationKindWebhook, Webhook: &WebhookDestination{Url: url}}
	}
	route := func(key, dest, filter string) Route {
		return Route{Key: key, Destination: dest, Filter: filter}
	}
	ok := EgressConfig{
		Destinations: []Destination{web("d1", "https://a.example.com")},
		Routes:       []Route{route("r1", "d1", "plant-1/#"), route("r2", "d1", "plant-1/+/line1")},
	}
	if err := ValidateEgress(ok, "plant-1"); err != nil {
		t.Fatalf("a good configuration was refused: %v", err)
	}
	sealed, name := "v1.AAAA", "uns"
	with := func(change func(*EgressConfig)) EgressConfig {
		c := EgressConfig{
			Destinations: append([]Destination(nil), ok.Destinations...),
			Routes:       append([]Route(nil), ok.Routes...),
		}
		change(&c)
		return c
	}
	for want, change := range map[string]func(*EgressConfig){
		"two destinations are called d1": func(c *EgressConfig) { c.Destinations = append(c.Destinations, web("d1", "https://b.example.com")) },
		"two routes are called r1":       func(c *EgressConfig) { c.Routes[1].Key = "r1" },
		"no destination d9":              func(c *EgressConfig) { c.Routes[0].Destination = "d9" },
		"has no settings for webhook":    func(c *EgressConfig) { c.Destinations[0].Webhook = nil },
		"settings for another kind": func(c *EgressConfig) {
			c.Destinations[0].Mqtt = &MqttDestination{Broker: "mqtts://b"}
		},
		"is not below plant-1": func(c *EgressConfig) { c.Routes[0].Filter = "raw/#" },
		"is not below":         func(c *EgressConfig) { c.Routes[0].Filter = "plant-10/#" },
		"only at the end":      func(c *EgressConfig) { c.Routes[0].Filter = "plant-1/#/x" },
		"a whole level":        func(c *EgressConfig) { c.Routes[0].Filter = "plant-1/a+" },
		"nobody has accepted":  func(c *EgressConfig) { c.Destinations[0].Webhook.Url = "http://a.example.com" },
		"needs a username": func(c *EgressConfig) {
			c.Destinations[0].Webhook = &WebhookDestination{Url: "https://a", SignIn: WebhookDestinationSignInBasic, PasswordSealed: &sealed}
		},
		"needs a token": func(c *EgressConfig) {
			c.Destinations[0].Webhook = &WebhookDestination{Url: "https://a", SignIn: WebhookDestinationSignInBearer}
		},
		"password but no username": func(c *EgressConfig) {
			c.Destinations[0] = Destination{Key: "d1", Kind: DestinationKindMqtt, Mqtt: &MqttDestination{Broker: "mqtts://b", PasswordSealed: &sealed}}
		},
		"broker.example.com is not encrypted": func(c *EgressConfig) {
			c.Destinations[0] = Destination{Key: "d1", Kind: DestinationKindMqtt, Mqtt: &MqttDestination{Broker: "mqtt://broker.example.com", Username: &name}}
		},
		"password belong in their own fields": func(c *EgressConfig) { c.Destinations[0].Webhook.Url = "https://u:p@a.example.com" },
		"cannot be sent by email": func(c *EgressConfig) {
			c.Destinations[0] = Destination{Key: "d1", Kind: DestinationKindEmail, Email: &EmailDestination{Host: "m"}}
		},
		"alarms cannot be sent to a database": func(c *EgressConfig) {
			c.Destinations[0] = Destination{Key: "d1", Kind: DestinationKindPostgres, Postgres: &PostgresDestination{Host: "h"}}
			c.Routes[0].Carries, c.Routes[0].Filter = RouteCarriesAlarms, AlarmTopic
		},
		"alarms are on _alarm/notice": func(c *EgressConfig) { c.Routes[0].Carries = RouteCarriesAlarms },
		"is a format for alarms":      func(c *EgressConfig) { c.Routes[0].Format = RouteFormatSlack },
		"mail server needs an encrypted connection": func(c *EgressConfig) {
			c.Routes = nil
			c.Destinations[0] = Destination{Key: "d1", Kind: DestinationKindEmail,
				Email: &EmailDestination{Host: "m", Username: &name, PasswordSealed: &sealed, AllowUnencrypted: true}}
		},
		"has no host": func(c *EgressConfig) { c.Destinations[0].Webhook.Url = "https:///x" },
		"cannot hold + or #": func(c *EgressConfig) {
			prefix := "a/#"
			c.Destinations[0] = Destination{Key: "d1", Kind: DestinationKindMqtt, Mqtt: &MqttDestination{Broker: "mqtts://b", TopicPrefix: &prefix}}
		},
	} {
		// Each change is made to settings of its own, not to ok's.
		c := with(func(c *EgressConfig) { c.Destinations[0] = web("d1", "https://a.example.com"); change(c) })
		err := ValidateEgress(c, "plant-1")
		if err == nil {
			err = ValidateDestination(c.Destinations[0])
		}
		if err == nil || !strings.Contains(err.Error(), want) {
			t.Errorf("want an error with %q, got %v", want, err)
		}
	}
}

// A browser accepts this address and Go does not. Refusing the document for it
// would stop every other route from being changed or turned off.
func TestADestinationThatCannotBeUsedDoesNotRefuseTheRest(t *testing.T) {
	bad := Destination{Key: "d1", Kind: DestinationKindWebhook, Webhook: &WebhookDestination{Url: "https://a.example.com/100%/x"}}
	c := EgressConfig{Destinations: []Destination{bad}, Routes: []Route{{Key: "r1", Destination: "d1", Filter: "plant-1/#"}}}
	if err := ValidateEgress(c, "plant-1"); err != nil {
		t.Errorf("the whole document is refused: %v", err)
	}
	if ValidateDestination(bad) == nil {
		t.Error("and the destination itself is not")
	}
}

// The address of a webhook can be its secret, and this error is published.
func TestARefusalDoesNotRepeatAWebhooksAddress(t *testing.T) {
	err := ValidateDestination(Destination{Key: "d1", Kind: DestinationKindWebhook,
		Webhook: &WebhookDestination{Url: "http://hooks.example.com/T0/secret?key=abc"}})
	if err == nil || strings.Contains(err.Error(), "secret") || strings.Contains(err.Error(), "abc") {
		t.Errorf("got %v", err)
	}
}
