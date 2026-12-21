//go:build e2e

// The console is served by the stack itself, so `make stack-up` is the whole
// of bringing the platform up: no separate `npm run dev`, and one origin for
// the page and the API it calls.
package e2e

import (
	"encoding/json"
	"io"
	"mime"
	"net/http"
	"regexp"
	"testing"
)

// consoleGet fetches a path from the console's origin, with the bearer token
// when one is given, and returns the status, the Content-Type and the body.
func consoleGet(t *testing.T, path, token string) (int, string, string) {
	t.Helper()
	req, err := http.NewRequest("GET", consoleURL+path, nil)
	if err != nil {
		t.Fatalf("build request for %s: %v", path, err)
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	resp, err := httpClient().Do(req)
	if err != nil {
		t.Fatalf("GET %s: %v", path, err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read %s: %v", path, err)
	}
	return resp.StatusCode, resp.Header.Get("Content-Type"), string(body)
}

// The page must be the built one. The source index.html also has a root div,
// but it loads /src/main.tsx, which only Vite's dev server can answer -- so a
// page without a bundle under /assets/ is the source tree served by mistake.
var bundleRef = regexp.MustCompile(`<script[^>]+src="(/assets/[^"]+\.js)"`)

func TestConsoleServesTheBuiltPage(t *testing.T) {
	status, _, page := consoleGet(t, "/", "")
	if status != http.StatusOK {
		t.Fatalf("GET / = %d, want 200", status)
	}
	if !regexp.MustCompile(`<div id="root">`).MatchString(page) {
		t.Fatalf("GET / is not the console's page:\n%s", page)
	}
	m := bundleRef.FindStringSubmatch(page)
	if m == nil {
		t.Fatalf("GET / references no bundle under /assets/, so it is not the build:\n%s", page)
	}

	// The page is useless if its script is not served, or is served with a
	// type a browser refuses to run as a module.
	status, ctype, _ := consoleGet(t, m[1], "")
	if status != http.StatusOK {
		t.Fatalf("GET %s = %d, want 200", m[1], status)
	}
	if mt, _, _ := mime.ParseMediaType(ctype); mt != "application/javascript" && mt != "text/javascript" {
		t.Errorf("GET %s Content-Type = %q, want a JavaScript type", m[1], ctype)
	}
}

// The console calls the API on its own origin, so /v1 has to reach the
// control API with the Authorization header intact. Both halves are checked:
// a refusal without the token proves the request reached control (the server
// in front of it has no notion of a token), and an answer with the token
// proves the header was passed through.
func TestConsoleProxiesTheControlAPI(t *testing.T) {
	if status, _, body := consoleGet(t, "/v1/lines", ""); status != http.StatusUnauthorized {
		t.Fatalf("GET /v1/lines without a token = %d, want 401 from control:\n%s", status, body)
	}

	status, _, body := consoleGet(t, "/v1/lines", controlToken)
	if status != http.StatusOK {
		t.Fatalf("GET /v1/lines with the token = %d, want 200:\n%s", status, body)
	}
	var reply struct {
		Lines []json.RawMessage `json:"lines"`
	}
	if err := json.Unmarshal([]byte(body), &reply); err != nil {
		t.Fatalf("GET /v1/lines is not control's JSON: %v\n%s", err, body)
	}
	if len(reply.Lines) == 0 {
		t.Errorf("GET /v1/lines lists no lines; the stack seeds two:\n%s", body)
	}
}
