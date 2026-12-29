package dest

import (
	"context"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
	"uns/gateway/internal/seal"
)

// sealed is a key, a password, and that password sealed with that key.
func sealed(t *testing.T) (seal.Key, string, string) {
	t.Helper()
	b, err := os.ReadFile("../../../../testdata/seal-vectors.json")
	if err != nil {
		t.Fatal(err)
	}
	var v struct {
		Key   string
		Cases []struct{ Password, Sealed string }
	}
	if err := json.Unmarshal(b, &v); err != nil {
		t.Fatal(err)
	}
	key, err := seal.Parse(v.Key)
	if err != nil {
		t.Fatal(err)
	}
	return key, v.Cases[0].Password, v.Cases[0].Sealed
}

func value(topic, v string) egress.Message {
	return egress.Message{Topic: topic, Payload: []byte(`{"value":` + v + `,"quality":"good","ts":"2026-12-29T10:00:00Z","source":"raw/a","model":"m","seq":3,"unit":"t"}`)}
}

func hook(t *testing.T, settings contracts.WebhookDestination, format contracts.RouteFormat, key seal.Key) egress.Destination {
	t.Helper()
	settings.AllowUnencrypted = strings.HasPrefix(settings.Url, "http://")
	d, err := Open(contracts.Destination{Key: "d1", Kind: contracts.DestinationKindWebhook, Webhook: &settings}, format, key)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(d.Close)
	return d
}

func isRefused(err error) bool {
	var r egress.Refused
	return errors.As(err, &r)
}

func TestAWebhookGetsAListWithEveryDigit(t *testing.T) {
	var bodies []string
	var header http.Header
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		bodies, header = append(bodies, r.Method+" "+r.URL.RequestURI()+" "+string(b)), r.Header
		w.WriteHeader(http.StatusAccepted)
	}))
	defer s.Close()
	key, password, text := sealed(t)
	name := "uns"
	d := hook(t, contracts.WebhookDestination{Url: s.URL + "/in?a=b", SignIn: contracts.WebhookDestinationSignInBasic,
		Username: &name, PasswordSealed: &text}, contracts.RouteFormatFlat, key)
	if err := d.Send(context.Background(), []egress.Message{value("plant-1/a", "9223372036854775807")}); err != nil {
		t.Fatal(err)
	}
	if want := `POST /in?a=b [{"path":"plant-1/a","value":9223372036854775807,"ts":"2026-12-29T10:00:00Z","quality":"good"}]`; bodies[0] != want {
		t.Errorf("sent %s, want %s", bodies[0], want)
	}
	r := http.Request{Header: header}
	if u, p, _ := r.BasicAuth(); u != name || p != password || header.Get("Content-Type") != "application/json" {
		t.Errorf("signed in as %q %q, headers %v", u, p, header)
	}

	d = hook(t, contracts.WebhookDestination{Url: s.URL, SignIn: contracts.WebhookDestinationSignInBearer, PasswordSealed: &text},
		contracts.RouteFormatEnvelope, key)
	if err := d.Send(context.Background(), []egress.Message{value("plant-1/a", "1"), value("plant-1/b", "null")}); err != nil {
		t.Fatal(err)
	}
	var list []map[string]any
	_, body, _ := strings.Cut(bodies[1], "/ ")
	if err := json.Unmarshal([]byte(body), &list); err != nil || len(list) != 2 || list[1]["topic"] != "plant-1/b" || list[1]["unit"] != "t" {
		t.Errorf("sent %s: %v", body, err)
	}
	if got := header.Get("Authorization"); got != "Bearer "+password {
		t.Errorf("Authorization: %q", got)
	}
}

func TestWhatAWebhooksAnswerMeans(t *testing.T) {
	moved := 0
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/moved-here" {
			moved++
		}
		var code int
		fmt.Sscanf(r.URL.Path, "/%d", &code)
		w.Header().Set("Location", "/moved-here")
		w.WriteHeader(code)
		fmt.Fprint(w, "because\nof this")
	}))
	defer s.Close()
	for code, want := range map[int]struct{ ok, refused bool }{
		200: {ok: true}, 204: {ok: true},
		400: {refused: true}, 413: {refused: true}, 422: {refused: true},
		401: {}, 403: {}, 404: {}, 429: {}, 500: {}, 503: {}, 302: {}, 307: {},
	} {
		d := hook(t, contracts.WebhookDestination{Url: fmt.Sprintf("%s/%d", s.URL, code)}, contracts.RouteFormatFlat, seal.Key{})
		err := d.Send(context.Background(), []egress.Message{value("a", "1")})
		if (err == nil) != want.ok || isRefused(err) != want.refused {
			t.Errorf("%d: %v (refused %v)", code, err, isRefused(err))
		}
		if err != nil && (!strings.Contains(err.Error(), fmt.Sprint(code)) || !strings.Contains(err.Error(), "because of this")) {
			t.Errorf("%d does not say what it answered: %v", code, err)
		}
	}
	if moved != 0 {
		t.Error("a redirect was followed")
	}
}

func TestAWebhookThatHangsUpIsSaidInWords(t *testing.T) {
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		if c, _, err := w.(http.Hijacker).Hijack(); err == nil {
			c.Close()
		}
	}))
	defer s.Close()
	d := hook(t, contracts.WebhookDestination{Url: s.URL}, contracts.RouteFormatFlat, seal.Key{})
	if err := d.Check(context.Background()); err == nil || !strings.Contains(err.Error(), "without an answer") {
		t.Errorf("got %v", err)
	}
}

// The address can be the secret, and what comes back here is published.
func TestAWebhooksErrorsHideItsAddressAndPassword(t *testing.T) {
	key, password, text := sealed(t)
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusNotFound)
		fmt.Fprintf(w, "Cannot POST %s, nor %s?%s with %s", r.URL.RequestURI(), r.URL.Path, r.URL.RawQuery, r.Header.Get("Authorization"))
	}))
	settings := contracts.WebhookDestination{Url: s.URL + "/T0/hidden-path?key=hidden-query",
		SignIn: contracts.WebhookDestinationSignInBearer, PasswordSealed: &text}
	d := hook(t, settings, contracts.RouteFormatFlat, key)
	answered := d.Send(context.Background(), []egress.Message{value("a", "1")})
	s.Close()
	gone := d.Send(context.Background(), []egress.Message{value("a", "1")})
	for _, err := range []error{answered, gone} {
		if err == nil || strings.Contains(err.Error(), "hidden") || strings.Contains(err.Error(), password) {
			t.Errorf("got %v", err)
		}
	}
	if !strings.Contains(gone.Error(), "refused") {
		t.Errorf("does not say what is wrong: %v", gone)
	}
}

func TestAPrivateAuthorityHasToBeGiven(t *testing.T) {
	s := httptest.NewTLSServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) {}))
	defer s.Close()
	s.Config.ErrorLog = nil
	settings := contracts.WebhookDestination{Url: s.URL}
	if err := hook(t, settings, contracts.RouteFormatFlat, seal.Key{}).Check(context.Background()); err == nil || !strings.Contains(err.Error(), "certificate") {
		t.Errorf("without the authority: %v", err)
	}
	ca := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: s.Certificate().Raw}))
	settings.CaCertificate = &ca
	if err := hook(t, settings, contracts.RouteFormatFlat, seal.Key{}).Check(context.Background()); err != nil {
		t.Errorf("with it: %v", err)
	}
	rubbish := "not a certificate"
	settings.CaCertificate = &rubbish
	if _, err := Open(contracts.Destination{Kind: contracts.DestinationKindWebhook, Webhook: &settings}, contracts.RouteFormatFlat, seal.Key{}); err == nil {
		t.Error("rubbish was taken for a certificate")
	}
}

func TestTryingAWebhookSendsAnEmptyList(t *testing.T) {
	var got string
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		got = r.Method + " " + string(b) + " " + r.Header.Get("UNS-Test")
		http.Error(w, "send me something", http.StatusBadRequest)
	}))
	defer s.Close()
	err := hook(t, contracts.WebhookDestination{Url: s.URL}, contracts.RouteFormatFlat, seal.Key{}).Check(context.Background())
	if got != "POST [] true" {
		t.Errorf("sent %q", got)
	}
	if err == nil || !strings.Contains(err.Error(), "send me something") {
		t.Errorf("its own message is not passed on: %v", err)
	}
}
