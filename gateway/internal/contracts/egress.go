package contracts

import (
	"errors"
	"fmt"
	"net/url"
	"strings"
)

// AlarmTopic is the one topic a route that carries alarms takes from.
const AlarmTopic = "_alarm/notice"

// ValidateEgress enforces the rules egress-config.schema.json cannot express:
// that names are used once and refer to something, and that a route stays
// inside the site. A destination that cannot be used is no reason to refuse
// the others: ValidateDestination is asked when it is opened, and its routes
// alone say what is wrong with it.
func ValidateEgress(c EgressConfig, site string) error {
	destinations := make(map[string]DestinationKind, len(c.Destinations))
	for _, d := range c.Destinations {
		if _, twice := destinations[d.Key]; twice {
			return fmt.Errorf("two destinations are called %s", d.Key)
		}
		destinations[d.Key] = d.Kind
	}
	routes := make(map[string]bool, len(c.Routes))
	for _, r := range c.Routes {
		if routes[r.Key] {
			return fmt.Errorf("two routes are called %s", r.Key)
		}
		routes[r.Key] = true
		kind, there := destinations[r.Destination]
		if !there {
			return fmt.Errorf("route %s: there is no destination %s", r.Key, r.Destination)
		}
		if err := validateRoute(r, kind, site); err != nil {
			return fmt.Errorf("route %s: %w", r.Key, err)
		}
	}
	return nil
}

// validateRoute holds together what a route takes, how, and where to.
func validateRoute(r Route, to DestinationKind, site string) error {
	chat := r.Format == RouteFormatSlack || r.Format == RouteFormatTeams
	if r.Carries != RouteCarriesAlarms {
		switch {
		case to == DestinationKindEmail:
			return errors.New("values cannot be sent by email")
		case chat:
			return fmt.Errorf("%s is a format for alarms", r.Format)
		}
		return validateFilter(r.Filter, site)
	}
	switch {
	case r.Filter != AlarmTopic:
		return fmt.Errorf("alarms are on %s, not on %s", AlarmTopic, r.Filter)
	case to == DestinationKindPostgres:
		return errors.New("alarms cannot be sent to a database")
	case chat && to != DestinationKindWebhook:
		return fmt.Errorf("%s is a format for a webhook", r.Format)
	}
	return nil
}

// ValidateDestination checks one destination by itself: that it has the
// settings its kind calls for, and that nothing leaves unencrypted unless
// somebody accepted it.
//
// The errors are reported back and shown, so none of them repeats a webhook's
// address, which can be its secret.
func ValidateDestination(d Destination) error {
	present := map[DestinationKind]bool{
		DestinationKindMqtt:     d.Mqtt != nil,
		DestinationKindWebhook:  d.Webhook != nil,
		DestinationKindPostgres: d.Postgres != nil,
		DestinationKindEmail:    d.Email != nil,
	}
	if !present[d.Kind] {
		return fmt.Errorf("it has no settings for %s", d.Kind)
	}
	for kind, there := range present {
		if there && kind != d.Kind {
			return fmt.Errorf("it is a %s and has settings for another kind, %s", d.Kind, kind)
		}
	}
	switch d.Kind {
	case DestinationKindMqtt:
		m := d.Mqtt
		if err := validateAddress(m.Broker, "mqtts", m.AllowUnencrypted); err != nil {
			return err
		}
		if m.PasswordSealed != nil && blank(m.Username) {
			return errors.New("there is a password but no username")
		}
		if m.TopicPrefix != nil {
			if strings.ContainsAny(*m.TopicPrefix, "+#") {
				return errors.New("the topic prefix cannot hold + or #")
			}
			if strings.HasSuffix(*m.TopicPrefix, "/") {
				return errors.New("the topic prefix ends with a slash")
			}
		}
	case DestinationKindWebhook:
		w := d.Webhook
		if err := validateAddress(w.Url, "https", w.AllowUnencrypted); err != nil {
			return err
		}
		if w.SignIn == WebhookDestinationSignInBasic && blank(w.Username) {
			return errors.New("signing in with a password needs a username")
		}
		if w.SignIn == WebhookDestinationSignInBearer && w.PasswordSealed == nil {
			return errors.New("signing in with a token needs a token")
		}
	case DestinationKindEmail:
		e := d.Email
		if (e.PasswordSealed != nil) == blank(e.Username) {
			return errors.New("signing in to a mail server needs a username and a password")
		}
		if e.AllowUnencrypted && !blank(e.Username) {
			return errors.New("signing in to a mail server needs an encrypted connection")
		}
	}
	return nil
}

func blank(s *string) bool { return s == nil || strings.TrimSpace(*s) == "" }

// validateAddress names the host at most, never the path or the query.
func validateAddress(address, encrypted string, accepted bool) error {
	u, err := url.Parse(address)
	if err != nil {
		return errors.New("its address cannot be read")
	}
	if u.Hostname() == "" {
		return errors.New("its address has no host")
	}
	if u.User != nil {
		return errors.New("a username and password belong in their own fields, not in the address")
	}
	if u.Scheme != encrypted && !accepted {
		return fmt.Errorf("the connection to %s is not encrypted, and nobody has accepted that", u.Hostname())
	}
	return nil
}

// validateFilter holds a route to the tree somebody modelled. The broker lets
// egress read nothing else; this says so before the broker does, in words.
func validateFilter(filter, site string) error {
	if !strings.HasPrefix(filter, site+"/") {
		return fmt.Errorf("%s is not below %s", filter, site)
	}
	levels := strings.Split(filter, "/")
	for i, level := range levels {
		if strings.Contains(level, "#") && (level != "#" || i != len(levels)-1) {
			return fmt.Errorf("%s: # can stand only at the end, by itself", filter)
		}
		if strings.Contains(level, "+") && level != "+" {
			return fmt.Errorf("%s: + stands for a whole level", filter)
		}
	}
	return nil
}
