package dest

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
)

type webhook struct {
	settings *contracts.WebhookDestination
	password string
	encode   func(egress.Message) ([]byte, error)
	format   contracts.RouteFormat
	client   *http.Client
	// secrets are what an answer may repeat and an error may not.
	secrets []string
}

func openWebhook(s *contracts.WebhookDestination, password string, format contracts.RouteFormat) (egress.Destination, error) {
	u, err := url.Parse(s.Url)
	if err != nil {
		return nil, errors.New("its address cannot be read")
	}
	tlsConfig, err := trust(u.Hostname(), s.CaCertificate)
	if err != nil {
		return nil, err
	}
	encode := egress.WithTopic
	if format == contracts.RouteFormatFlat {
		encode = egress.Flat
	}
	w := &webhook{
		settings: s, password: password, encode: encode, format: format,
		client: &http.Client{
			Transport: &http.Transport{
				Proxy:               http.ProxyFromEnvironment,
				TLSClientConfig:     tlsConfig,
				TLSHandshakeTimeout: connectLimitSeconds * time.Second,
				ForceAttemptHTTP2:   true,
				IdleConnTimeout:     90 * time.Second,
			},
			// Followed, it would send the data and the password to an address
			// nobody typed.
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		},
	}
	for _, secret := range []string{password, u.RequestURI(), u.EscapedPath(), u.Path, u.RawQuery} {
		if len(secret) > 1 { // not the "/" of an address without a path
			w.secrets = append(w.secrets, secret)
		}
	}
	return w, nil
}

func (w *webhook) Close() { w.client.CloseIdleConnections() }

func (w *webhook) Check(ctx context.Context) error {
	body := []byte("[]")
	const text = "This is a test. Alarms can be sent here."
	// Slack and Teams refuse an empty list, and take what somebody can read.
	switch chat(w.settings.Url) {
	case contracts.RouteFormatSlack:
		body, _ = egress.SlackText(text)
	case contracts.RouteFormatTeams:
		body, _ = egress.TeamsText(text)
	}
	return w.post(ctx, body, http.Header{"Uns-Test": {"true"}})
}

// chat is the format an address takes, when it is a chat service's.
func chat(address string) contracts.RouteFormat {
	u, err := url.Parse(address)
	if err != nil {
		return ""
	}
	host := strings.ToLower(u.Hostname())
	switch {
	case host == "hooks.slack.com":
		return contracts.RouteFormatSlack
	case strings.HasSuffix(host, ".logic.azure.com"), strings.HasSuffix(host, ".powerplatform.com"),
		strings.HasSuffix(host, ".webhook.office.com"):
		return contracts.RouteFormatTeams
	}
	return ""
}

func (w *webhook) Send(ctx context.Context, batch []egress.Message) error {
	switch w.format {
	case contracts.RouteFormatSlack, contracts.RouteFormatTeams:
		notices, err := egress.ReadNotices(batch)
		if err != nil {
			return err
		}
		write := egress.Slack
		if w.format == contracts.RouteFormatTeams {
			write = egress.Teams
		}
		body, err := write(notices)
		if err != nil {
			return err
		}
		return w.post(ctx, body, nil)
	}
	body := []byte("[")
	for i, m := range batch {
		encode := w.encode
		if m.Topic == egress.AlarmTopic {
			encode = asItIs
		}
		b, err := encode(m)
		if err != nil {
			return egress.Refused{Err: err}
		}
		if i > 0 {
			body = append(body, ',')
		}
		body = append(body, b...)
	}
	return w.post(ctx, append(body, ']'), nil)
}

func asItIs(m egress.Message) ([]byte, error) {
	_, err := egress.ReadNotice(m)
	return m.Payload, err
}

func (w *webhook) post(ctx context.Context, body []byte, header http.Header) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, w.settings.Url, bytes.NewReader(body))
	if err != nil {
		return errors.New("its address cannot be read")
	}
	if header != nil {
		req.Header = header
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("User-Agent", "UNS")
	// A server may close a kept connection just as this goes out. With this the
	// library asks again on a new one, which it does not do for a POST unless
	// told that twice does no harm. The empty value is not sent.
	req.Header["X-Idempotency-Key"] = []string{}
	switch w.settings.SignIn {
	case contracts.WebhookDestinationSignInBasic:
		req.SetBasicAuth(deref(w.settings.Username), w.password)
	case contracts.WebhookDestinationSignInBearer:
		req.Header.Set("Authorization", "Bearer "+w.password)
	}

	resp, err := w.client.Do(req)
	if err != nil {
		// The library's own message begins with the whole address.
		var of *url.Error
		if errors.As(err, &of) {
			err = of.Err
		}
		if errors.Is(err, io.EOF) {
			return errors.New("it ended the connection without an answer")
		}
		return errors.New(w.quiet(err.Error()))
	}
	defer resp.Body.Close()
	said, _ := io.ReadAll(io.LimitReader(resp.Body, 4<<10))
	if resp.StatusCode >= 200 && resp.StatusCode < 300 {
		return nil
	}
	err = fmt.Errorf("it answered %s", resp.Status)
	if text := strings.Join(strings.Fields(w.quiet(string(said))), " "); text != "" {
		err = fmt.Errorf("%w: %s", err, text)
	}
	switch resp.StatusCode {
	case http.StatusBadRequest, http.StatusRequestEntityTooLarge, http.StatusUnprocessableEntity:
		return egress.Refused{Err: err}
	case http.StatusTooManyRequests, http.StatusServiceUnavailable:
		return egress.Later{Err: err, After: retryAfter(resp.Header.Get("Retry-After"))}
	}
	return err
}

// retryAfter reads both ways of saying it: seconds, or a time.
func retryAfter(said string) time.Duration {
	if seconds, err := strconv.Atoi(said); err == nil {
		return time.Duration(min(max(seconds, 0), 86400)) * time.Second
	}
	if at, err := http.ParseTime(said); err == nil {
		return time.Until(at)
	}
	return 0
}

// quiet takes out what must not be published: an answer often repeats the
// address it was asked at.
func (w *webhook) quiet(s string) string {
	for _, secret := range w.secrets {
		s = strings.ReplaceAll(s, secret, "…")
	}
	return s
}
