// Package source is the OPC UA driver: it subscribes to a server's monitored
// items and reports every value change.
//
// It is one implementation of driver.Driver, and the only place in the gateway
// that may name an OPC UA type. Everything it hands onward is neutral --
// including quality, which it maps from ua.StatusCode here, because the rule
// for reading one is OPC UA's and belongs with OPC UA.
//
// The gateway is read-only. Nothing here calls a write, a method or any other
// mutating OPC UA service, and TestNoWriteCalls enforces that across the
// module.
package source

import (
	"context"
	"crypto/rand"
	"crypto/rsa"
	"crypto/x509"
	"crypto/x509/pkix"
	"errors"
	"fmt"
	"log/slog"
	"math/big"
	"net/url"
	"strings"
	"time"

	"github.com/gopcua/opcua"
	"github.com/gopcua/opcua/ua"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
	"uns/gateway/internal/seal"
)

// Sample and StateFunc are the neutral types, re-exported so this package's
// own callers need not import both.
type (
	Sample    = driver.Sample
	StateFunc = driver.StateFunc
)

// Driver is the OPC UA driver, for the supervisor to dispatch to.
type Driver struct {
	// AllowInsecure permits an unencrypted session to any device. It is for
	// the test stack. Otherwise each device needs somebody to have accepted
	// that for it: `allow_unencrypted` in its own settings.
	AllowInsecure bool

	// Passwords opens the ones people typed into the console.
	Passwords seal.Key
}

// Protocol answers to the `protocol` discriminator in gateway-config.
func (Driver) Protocol() string { return "opcua" }

// quality maps an OPC UA status code onto the platform's two-value quality.
//
// A status code carries its severity in the top two bits: 00 is Good, 01 is
// Uncertain and 10 is Bad. Both Uncertain and Bad become driver.Bad, because a
// consumer that cannot act differently on the two is better served by trusting
// neither. driver.Quality has no "stale": that belongs to the modelling
// engine, which marks a tag stale when its gateway goes silent, and a gateway
// cannot report its own silence.
func quality(code ua.StatusCode) driver.Quality {
	const severityMask = 0xC000_0000
	if uint32(code)&severityMask == 0 {
		return driver.Good
	}
	return driver.Bad
}

const (
	backoffMin = 1 * time.Second
	backoffMax = 30 * time.Second
)

// Run connects to the source, subscribes to every configured tag, and streams
// value changes to out. It reconnects with exponential backoff and
// re-subscribes, and returns only when ctx is done: an OPC UA server that
// restarts, or a PLC put into STOP, must not end the gateway's work.
func (d Driver) Run(
	ctx context.Context,
	cfg contracts.Source,
	out chan<- Sample,
	state StateFunc,
) error {
	// contracts.ValidateSource guarantees the pairing, so a nil here means the
	// source reached a driver without passing through config.Parse. Refuse it
	// rather than panic on the first field read.
	if cfg.Protocol != contracts.SourceProtocolOpcua || cfg.Opcua == nil {
		return fmt.Errorf("source %s is not an opcua source", cfg.SourceId)
	}
	if len(cfg.Opcua.Tags) == 0 {
		return fmt.Errorf("source %s has no tags", cfg.SourceId)
	}

	// An unencrypted session nobody accepted can never succeed, so it is
	// refused here rather than inside an attempt. Left to the retry loop it
	// would look like a server that cannot be reached.
	conn := connectionOf(cfg)
	conn.key = d.Passwords
	if err := insecureRefusal(conn, d.AllowInsecure); err != nil {
		return err
	}

	// One client certificate for the lifetime of the process. Regenerating it
	// per attempt would churn a real server's trust list.
	var certDER []byte
	var key *rsa.PrivateKey
	if needsCertificate(conn) {
		var err error
		certDER, key, err = selfSignedCert(string(cfg.SourceId))
		if err != nil {
			return fmt.Errorf("source %s: client certificate: %w", cfg.SourceId, err)
		}
	}

	backoff := backoffMin
	for {
		if ctx.Err() != nil {
			return nil
		}

		connected, err := session(ctx, cfg, conn, d.AllowInsecure, out, state, certDER, key)
		if ctx.Err() != nil {
			return nil
		}
		if err != nil {
			// A failed attempt is normal operation, not a reason to stop: the
			// server may be restarting or the PLC may be in STOP. It is still
			// logged, because "source disconnected" with no reason is not
			// something an operator can act on.
			slog.Warn("opc ua source attempt failed",
				"source", string(cfg.SourceId),
				"endpoint", string(cfg.Opcua.Endpoint),
				"retry_in", backoff.String(),
				"error", err)
			// session reports disconnected from its own defer, but only once it
			// has reached the point of streaming. Every failure before that --
			// no route, bad certificate, every tag rejected -- returns without
			// ever having said anything, and those are exactly the ones an
			// operator needs health to show. So this is not redundant with the
			// defer; it is the only report on the paths that matter most.
			// sourceStates.set ignores a repeat of the same state, which is what
			// makes the overlap on the streaming path harmless.
			state(string(cfg.SourceId), false, err.Error(), time.Now().UTC())
		}

		// A session that got as far as connecting means the server is
		// reachable, so the next blip starts from one second again. Without
		// this reset a long outage would leave the backoff at its maximum for
		// the rest of the process, and a momentary drop hours later would cost
		// thirty seconds of data.
		if connected {
			backoff = backoffMin
		}

		select {
		case <-ctx.Done():
			return nil
		case <-time.After(backoff):
		}
		backoff *= 2
		if backoff > backoffMax {
			backoff = backoffMax
		}
	}
}

// session runs one connection: connect, subscribe, stream until something
// fails or ctx is done. It reports whether the session ever reached the point
// of streaming, which is what tells Run the server is reachable.
func session(
	ctx context.Context,
	cfg contracts.Source,
	conn connection,
	allowInsecure bool,
	out chan<- Sample,
	state StateFunc,
	certDER []byte,
	key *rsa.PrivateKey,
) (bool, error) {
	sourceID := string(cfg.SourceId)

	opts, err := clientOptions(ctx, conn, allowInsecure, certDER, key)
	if err != nil {
		return false, err
	}
	client, err := opcua.NewClient(string(cfg.Opcua.Endpoint), opts...)
	if err != nil {
		return false, fmt.Errorf("source %s: new client: %w", sourceID, err)
	}
	if err := client.Connect(ctx); err != nil {
		return false, fmt.Errorf("source %s: connect: %w", sourceID, err)
	}
	defer func() { _ = client.Close(ctx) }()

	notifications := make(chan *opcua.PublishNotificationData, 1024)
	// The subscription's publishing interval is how often the server sends
	// what it has sampled, and it is deliberately NOT the sampling interval.
	// gopcua maps SubscriptionParameters.Interval to RequestedPublishingInterval,
	// so sampling_interval_ms: 1000 on a slow tag used to add up to a second
	// of delay AFTER sampling -- and the p95 target excludes the sampling
	// interval, not the publishing interval, so that one setting consumed the
	// whole budget.
	sub, err := client.Subscribe(ctx, &opcua.SubscriptionParameters{
		Interval: publishingInterval,
	}, notifications)
	if err != nil {
		return false, fmt.Errorf("source %s: subscribe: %w", sourceID, err)
	}
	defer func() { _ = sub.Cancel(ctx) }()

	// Monitor every tag, remembering which handle is which node so a
	// notification can name the tag it belongs to.
	nodeOf := make(map[uint32]string, len(cfg.Opcua.Tags))
	requests := make([]*ua.MonitoredItemCreateRequest, 0, len(cfg.Opcua.Tags))
	// A tag that cannot be had costs that tag, not the source. Failing the
	// whole session meant one mistyped or renamed node id stopped all the
	// others: the gateway retried forever, collected nothing from the other
	// 999 tags, and logged "StatusBadNodeIDUnknown" every thirty seconds. A
	// PLC program can be changed under a validated configuration at any time,
	// so this is not only an operator typo.
	rejected := make([]string, 0, len(cfg.Opcua.Tags))
	for _, tag := range cfg.Opcua.Tags {
		id, err := ua.ParseNodeID(tag)
		if err != nil {
			rejected = append(rejected, fmt.Sprintf("%s (%s)", tag, err))
			continue
		}
		handle := uint32(len(requests) + 1)
		nodeOf[handle] = tag

		req := opcua.NewMonitoredItemCreateRequestWithDefaults(id, ua.AttributeIDValue, handle)
		req.RequestedParameters.SamplingInterval = float64(samplingInterval(cfg).Milliseconds())
		req.RequestedParameters.QueueSize = uint32(queueSize(cfg))
		// Keep the oldest on overflow: a short pulse that has already been
		// queued must not be thrown away to make room for a later sample.
		req.RequestedParameters.DiscardOldest = false
		requests = append(requests, req)
	}

	if len(requests) > 0 {
		res, err := sub.Monitor(ctx, ua.TimestampsToReturnBoth, requests...)
		if err != nil {
			return false, fmt.Errorf("source %s: monitor: %w", sourceID, err)
		}
		for i, r := range res.Results {
			if r.StatusCode != ua.StatusOK {
				handle := uint32(i + 1)
				rejected = append(rejected, fmt.Sprintf("%s (%s)", nodeOf[handle], r.StatusCode))
				delete(nodeOf, handle)
			}
		}
	}
	if len(rejected) > 0 {
		slog.Warn("some tags were rejected and are not being collected; "+
			"they are retried on the next reconnect",
			"source", sourceID, "rejected", len(rejected),
			"of", len(cfg.Opcua.Tags), "tags", strings.Join(rejected, ", "))
	}
	if len(rejected) == len(cfg.Opcua.Tags) {
		// Nothing at all is being collected, so this is not a working session:
		// report it and let the retry loop back off, rather than sitting on a
		// subscription that can never deliver.
		return false, fmt.Errorf("source %s: every tag was rejected: %s",
			sourceID, strings.Join(rejected, ", "))
	}

	// The client runs its own publish loop from Connect, so there is nothing
	// to pump here.
	state(sourceID, true, "", time.Now().UTC())
	// In a function of its own: the arguments of a plain defer are worked out
	// here, which would date the end of the connection to its beginning.
	defer func() { state(sourceID, false, "", time.Now().UTC()) }()

	// A server that dies mid-subscription may simply go quiet rather than
	// delivering an error, so the connection state is polled as well as the
	// notification channel.
	watchdog := time.NewTicker(time.Second)
	defer watchdog.Stop()

	for {
		select {
		case <-ctx.Done():
			return true, nil
		case <-watchdog.C:
			if st := client.State(); st != opcua.Connected {
				return true, fmt.Errorf("source %s: connection is %s", sourceID, st)
			}
		case n, ok := <-notifications:
			if !ok {
				return true, errors.New("notification channel closed")
			}
			if n.Error != nil {
				return true, fmt.Errorf("source %s: notification: %w", sourceID, n.Error)
			}
			change, isChange := n.Value.(*ua.DataChangeNotification)
			if !isChange {
				continue // keep-alives and event notifications are not samples
			}
			for _, item := range change.MonitoredItems {
				s, ok := toSample(sourceID, nodeOf, item)
				if !ok {
					continue
				}
				select {
				case out <- s:
				case <-ctx.Done():
					return true, nil
				}
			}
		}
	}
}

// toSample converts one monitored item notification. A handle the subscription
// does not know about is skipped rather than guessed at.
func toSample(
	sourceID string,
	nodeOf map[uint32]string,
	item *ua.MonitoredItemNotification,
) (Sample, bool) {
	if item == nil || item.Value == nil {
		return Sample{}, false
	}
	nodeID, known := nodeOf[item.ClientHandle]
	if !known {
		return Sample{}, false
	}

	now := time.Now().UTC()
	s := Sample{
		SourceID:    sourceID,
		Address:     nodeID,
		Quality:     quality(item.Value.Status),
		SourceTime:  item.Value.SourceTimestamp.UTC(),
		GatewayTime: now,
	}
	if v := item.Value.Value; v != nil {
		s.DataType = TypeName(v.Type())
		s.Value = v.Value()
	}
	return s, true
}

// TypeName is the OPC UA built-in type name for a variant type, as the raw
// envelope's `type` field spells it.
//
// Types the envelope cannot carry -- byte strings, GUIDs, node ids, structures
// and the rest -- return the empty string. The envelope reports those as a
// bad-quality null, so the value is visibly absent rather than silently
// dropped.
func TypeName(t ua.TypeID) string {
	switch t {
	case ua.TypeIDBoolean:
		return "Boolean"
	case ua.TypeIDSByte:
		return "SByte"
	case ua.TypeIDByte:
		return "Byte"
	case ua.TypeIDInt16:
		return "Int16"
	case ua.TypeIDUint16:
		return "UInt16"
	case ua.TypeIDInt32:
		return "Int32"
	case ua.TypeIDUint32:
		return "UInt32"
	case ua.TypeIDInt64:
		return "Int64"
	case ua.TypeIDUint64:
		return "UInt64"
	case ua.TypeIDFloat:
		return "Float"
	case ua.TypeIDDouble:
		return "Double"
	case ua.TypeIDString:
		return "String"
	case ua.TypeIDDateTime:
		return "DateTime"
	default:
		return ""
	}
}

// publishingInterval is how often the server delivers what it has sampled.
// Short and independent of any tag's sampling interval, because it is pure
// added latency for every tag in the subscription.
const publishingInterval = 100 * time.Millisecond

func samplingInterval(cfg contracts.Source) time.Duration {
	return time.Duration(cfg.Opcua.SamplingIntervalMs) * time.Millisecond
}

func queueSize(cfg contracts.Source) int {
	if cfg.Opcua.QueueSize <= 0 {
		return 100
	}
	return cfg.Opcua.QueueSize
}

// connection is how to reach an OPC UA server, with nothing in it about what
// to collect once there.
//
// It exists because two things need to open a session: collection, from a
// configured source, and discovery, from a DiscoveryRequest that deliberately
// carries no tag list. Everything below the session -- endpoint matching,
// certificates, authentication, and above all the refusal of an unencrypted
// session -- is identical for both, and giving browse its own copy of that
// path would be giving it its own copy of the one check that stops a
// configuration turning encryption off for itself.
type connection struct {
	// what to call it in an error a person reads
	sourceID    string
	endpoint    string
	policy      string
	mode        string
	username    string
	sealed      *string
	passwordEnv *string
	// Somebody accepted that this device is read without encryption.
	allowUnencrypted bool
	key              seal.Key
}

func connectionOf(cfg contracts.Source) connection {
	c := connection{
		sourceID:         string(cfg.SourceId),
		endpoint:         string(cfg.Opcua.Endpoint),
		policy:           string(cfg.Opcua.SecurityPolicy),
		mode:             string(cfg.Opcua.SecurityMode),
		sealed:           cfg.Opcua.PasswordSealed,
		passwordEnv:      cfg.Opcua.PasswordEnv,
		allowUnencrypted: cfg.Opcua.AllowUnencrypted,
	}
	if cfg.Opcua.Username != nil {
		c.username = *cfg.Opcua.Username
	}
	return c
}

// connectionOfRequest reads the same connection out of a discovery request.
//
// The two spellings of these fields -- gateway-config's opcua_settings and
// discovery-request's opcua_connection -- meet here, and TestConnectionFields
// holds them to each other so a field added to one and not the other is caught
// at build time rather than by a browse that quietly ignores a username.
func connectionOfRequest(req contracts.DiscoveryRequest) connection {
	if req.Opcua == nil {
		return connection{sourceID: req.SourceId}
	}
	c := connection{
		sourceID:         req.SourceId,
		endpoint:         string(req.Opcua.Endpoint),
		policy:           string(req.Opcua.SecurityPolicy),
		mode:             string(req.Opcua.SecurityMode),
		sealed:           req.Opcua.PasswordSealed,
		passwordEnv:      req.Opcua.PasswordEnv,
		allowUnencrypted: req.Opcua.AllowUnencrypted,
	}
	if req.Opcua.Username != nil {
		c.username = *req.Opcua.Username
	}
	return c
}

func needsCertificate(c connection) bool {
	return c.policy != string(contracts.OpcuaSettingsSecurityPolicyNone) ||
		c.mode != string(contracts.OpcuaSettingsSecurityModeNone)
}

// insecureRefusal reports why an unencrypted session may not be opened, or
// nil when it may.
//
// Either half being None drops protection, so the two are checked together
// rather than letting a mixed pair pass whichever branch it is not caught by.
func insecureRefusal(c connection, allowInsecure bool) error {
	if allowInsecure || c.allowUnencrypted {
		return nil
	}
	if c.policy != string(contracts.OpcuaSettingsSecurityPolicyNone) &&
		c.mode != string(contracts.OpcuaSettingsSecurityModeNone) {
		return nil
	}
	return fmt.Errorf(
		"source %s: security_policy %q with security_mode %q is unencrypted, "+
			"and nobody has accepted that for this device", c.sourceID, c.policy, c.mode)
}

// clientOptions builds the gopcua options for one attempt. Security is taken
// from the server's own matching endpoint, because Sign and Encrypt needs the
// server's certificate, which only endpoint discovery supplies.
func clientOptions(
	ctx context.Context,
	c connection,
	allowInsecure bool,
	certDER []byte,
	key *rsa.PrivateKey,
) ([]opcua.Option, error) {
	sourceID, policy, mode := c.sourceID, c.policy, c.mode

	// Checked again here, not only in Run: clientOptions is what hands the
	// security settings to the client, so the refusal belongs next to the
	// place it would otherwise be bypassed. Discovery reaches the client
	// through this function too, and through no other, which is what keeps a
	// browse from being a way around the gateway-wide switch.
	if err := insecureRefusal(c, allowInsecure); err != nil {
		return nil, err
	}

	authOpt, tokenType, err := authOption(c)
	if err != nil {
		return nil, err
	}

	endpoints, err := opcua.GetEndpoints(ctx, c.endpoint)
	if err != nil {
		return nil, fmt.Errorf("source %s: get endpoints: %w", sourceID, err)
	}
	ep := matchEndpoint(endpoints, policy, mode)
	if ep == nil {
		return nil, fmt.Errorf("source %s: no endpoint offers %s with %s",
			sourceID, policy, mode)
	}

	opts := []opcua.Option{
		opcua.SecurityFromEndpoint(ep, tokenType),
		authOpt,
		// Own the reconnect. gopcua's own retry loop would keep the session
		// object alive and retry underneath us, so a dropped connection would
		// never surface here: health would keep reporting the source as
		// connected through an outage, and the subscription would not be
		// recreated on our terms.
		opcua.AutoReconnect(false),
	}
	if certDER != nil && key != nil {
		opts = append(opts, opcua.Certificate(certDER), opcua.PrivateKey(key))
	}
	return opts, nil
}

func authOption(c connection) (opcua.Option, ua.UserTokenType, error) {
	if c.username == "" {
		return opcua.AuthAnonymous(), ua.UserTokenTypeAnonymous, nil
	}
	password, err := c.key.Password(c.sealed, c.passwordEnv)
	if err != nil {
		return nil, 0, fmt.Errorf("source %s: %w", c.sourceID, err)
	}
	if password == "" {
		return nil, 0, fmt.Errorf("source %s: username %q without a password",
			c.sourceID, c.username)
	}
	return opcua.AuthUsername(c.username, password), ua.UserTokenTypeUserName, nil
}

// securityMode maps a configured mode name onto the OPC UA enum.
//
// Comparing against ua.MessageSecurityMode.String() does not work: it returns
// the Go constant's name, "MessageSecurityModeNone", not the "None" that
// configuration and the OPC UA specification use.
func securityMode(mode string) (ua.MessageSecurityMode, bool) {
	switch mode {
	case "None":
		return ua.MessageSecurityModeNone, true
	case "Sign":
		return ua.MessageSecurityModeSign, true
	case "SignAndEncrypt":
		return ua.MessageSecurityModeSignAndEncrypt, true
	default:
		return ua.MessageSecurityModeInvalid, false
	}
}

// matchEndpoint picks the endpoint offering exactly the requested policy and
// mode. Policy is compared on the URI's last segment, so configuration can
// name "Basic256Sha256" rather than the full URI.
func matchEndpoint(endpoints []*ua.EndpointDescription, policy, mode string) *ua.EndpointDescription {
	want, ok := securityMode(mode)
	if !ok {
		return nil
	}
	for _, ep := range endpoints {
		if ep == nil {
			continue
		}
		if !policyMatches(ep.SecurityPolicyURI, policy) {
			continue
		}
		if ep.SecurityMode != want {
			continue
		}
		return ep
	}
	return nil
}

// policyMatches compares a configured policy name against an endpoint's policy
// URI. Configuration names the short form, "Basic256Sha256", while the URI is
// http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256 -- note the '#',
// not a final '/', which is where the short name actually begins.
func policyMatches(uri, policy string) bool {
	if uri == policy {
		return true
	}
	if i := strings.LastIndexAny(uri, "#/"); i >= 0 {
		return uri[i+1:] == policy
	}
	return false
}

// selfSignedCert makes the client certificate a secured session needs. A real
// deployment pre-trusts a long-lived certificate on the server; this one is
// generated per process, which works against a server configured to trust
// client certificates and is what the test server does.
func selfSignedCert(sourceID string) ([]byte, *rsa.PrivateKey, error) {
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		return nil, nil, fmt.Errorf("generate key: %w", err)
	}
	serial, err := rand.Int(rand.Reader, new(big.Int).Lsh(big.NewInt(1), 128))
	if err != nil {
		return nil, nil, fmt.Errorf("generate serial: %w", err)
	}

	appURI := "urn:uns:gateway:" + sourceID
	template := x509.Certificate{
		SerialNumber: serial,
		Subject:      pkix.Name{CommonName: "uns-gateway", Organization: []string{"uns"}},
		NotBefore:    time.Now().Add(-time.Hour),
		NotAfter:     time.Now().Add(365 * 24 * time.Hour),
		KeyUsage: x509.KeyUsageDigitalSignature | x509.KeyUsageKeyEncipherment |
			x509.KeyUsageDataEncipherment | x509.KeyUsageCertSign,
		ExtKeyUsage:           []x509.ExtKeyUsage{x509.ExtKeyUsageClientAuth},
		BasicConstraintsValid: true,
		// OPC UA requires the application URI in the SAN, and a server checks
		// it against the session's application description.
		URIs: []*url.URL{{Scheme: "urn", Opaque: appURI[4:]}},
	}
	der, err := x509.CreateCertificate(rand.Reader, &template, &template, &key.PublicKey, key)
	if err != nil {
		return nil, nil, fmt.Errorf("create certificate: %w", err)
	}
	return der, key, nil
}
