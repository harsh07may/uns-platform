// Package dest is the systems a route can send to.
package dest

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"fmt"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
	"uns/gateway/internal/seal"
)

// connectLimit is how long a connection may take to be made.
const connectLimitSeconds = 10

// Open prepares a destination and connects to nothing yet.
func Open(d contracts.Destination, format contracts.RouteFormat, key seal.Key) (egress.Destination, error) {
	if err := contracts.ValidateDestination(d); err != nil {
		return nil, err
	}
	switch d.Kind {
	case contracts.DestinationKindMqtt:
		password, err := key.Password(d.Mqtt.PasswordSealed, nil)
		if err != nil {
			return nil, err
		}
		return openMQTT(d.Mqtt, password, format)
	case contracts.DestinationKindWebhook:
		password, err := key.Password(d.Webhook.PasswordSealed, nil)
		if err != nil {
			return nil, err
		}
		return openWebhook(d.Webhook, password, format)
	case contracts.DestinationKindPostgres:
		password, err := key.Password(d.Postgres.PasswordSealed, nil)
		if err != nil {
			return nil, err
		}
		return openPostgres(d.Postgres, password)
	case contracts.DestinationKindEmail:
		password, err := key.Password(d.Email.PasswordSealed, nil)
		if err != nil {
			return nil, err
		}
		return openEmail(d.Email, password)
	}
	return nil, fmt.Errorf("there is no kind of destination called %q", d.Kind)
}

// Check tries a destination that may not be saved yet.
func Check(ctx context.Context, d contracts.Destination, key seal.Key) error {
	to, err := Open(d, contracts.RouteFormatEnvelope, key)
	if err != nil {
		return err
	}
	defer to.Close()
	return to.Check(ctx)
}

// trust is how a destination's certificate is checked: against the public
// authorities, and the private one somebody gave. There is no way to turn it
// off.
func trust(host string, authority *string) (*tls.Config, error) {
	c := &tls.Config{ServerName: host, MinVersion: tls.VersionTLS12}
	if authority == nil || *authority == "" {
		return c, nil
	}
	pool, err := x509.SystemCertPool()
	if err != nil {
		pool = x509.NewCertPool()
	}
	if !pool.AppendCertsFromPEM([]byte(*authority)) {
		return nil, errors.New("the certificate of its authority is not a certificate in PEM form")
	}
	c.RootCAs = pool
	return c, nil
}

func deref(s *string) string {
	if s == nil {
		return ""
	}
	return *s
}
