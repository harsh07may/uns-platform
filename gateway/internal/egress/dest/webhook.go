package dest

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
)

type webhook struct {
	settings *contracts.WebhookDestination
	password string
	encode   func(egress.Message) ([]byte, error)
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
		settings: s, password: password, encode: encode,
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
	return w.post(ctx, []byte("[]"), http.Header{"Uns-Test": {"true"}})
}

func (w *webhook) Send(ctx context.Context, batch []egress.Message) error {
	body := []byte("[")
	for i, m := range batch {
		b, err := w.encode(m)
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
	}
	return err
}

// quiet takes out what must not be published: an answer often repeats the
// address it was asked at.
func (w *webhook) quiet(s string) string {
	for _, secret := range w.secrets {
		s = strings.ReplaceAll(s, secret, "…")
	}
	return s
}
