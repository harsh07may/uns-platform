//go:build e2e

// The console is served by the stack itself, so `make stack-up` is the whole
// of bringing the platform up: no separate `npm run dev`, and one origin for
// the page and the API it calls.
package e2e

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"mime"
	"net/http"
	"regexp"
	"strings"
	"testing"
	"time"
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

// consoleDo sends one request to the console's origin with the given headers
// and returns the status, the Set-Cookie header and the body.
func consoleDo(t *testing.T, method, path, body string, headers map[string]string) (int, string, string) {
	t.Helper()
	var reader io.Reader
	if body != "" {
		reader = strings.NewReader(body)
	}
	req, err := http.NewRequest(method, consoleURL+path, reader)
	if err != nil {
		t.Fatalf("build %s %s: %v", method, path, err)
	}
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	for k, v := range headers {
		req.Header.Set(k, v)
	}
	resp, err := httpClient().Do(req)
	if err != nil {
		t.Fatalf("%s %s: %v", method, path, err)
	}
	defer resp.Body.Close()
	out, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read %s %s: %v", method, path, err)
	}
	return resp.StatusCode, resp.Header.Get("Set-Cookie"), string(out)
}

// A person signs in through the same origin the browser uses, carries only
// the cookie, and is held to their role -- the whole of Phase 1 in one path.
func TestConsoleSignsInAPerson(t *testing.T) {
	bootstrap := map[string]string{"Authorization": "Bearer " + controlToken}
	email := fmt.Sprintf("e2e-%d@example.test", time.Now().UnixNano())
	const password = "sixteen-chars-ok"

	user := fmt.Sprintf(`{"email":%q,"name":"E2E","role":"viewer","password":%q}`, email, password)
	if status, _, body := consoleDo(t, "POST", "/v1/users", user, bootstrap); status != http.StatusCreated {
		t.Fatalf("create the viewer: %d %s", status, body)
	}
	// Leave the install's people list as it was: there is no delete route,
	// and a stack someone is using should not collect test accounts.
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		if _, err := connectDB(t).Exec(ctx, "DELETE FROM users WHERE email = $1", email); err != nil {
			t.Errorf("remove the test account: %v", err)
		}
	})

	signIn := fmt.Sprintf(`{"email":%q,"password":%q}`, email, password)
	status, setCookie, body := consoleDo(t, "POST", "/v1/session", signIn, nil)
	if status != http.StatusNoContent {
		t.Fatalf("sign in: %d %s", status, body)
	}
	for _, want := range []string{"uns_session=", "HttpOnly", "SameSite=Strict"} {
		if !strings.Contains(setCookie, want) {
			t.Fatalf("the session cookie lacks %q: %s", want, setCookie)
		}
	}
	cookie := map[string]string{"Cookie": strings.SplitN(setCookie, ";", 2)[0]}

	status, _, body = consoleDo(t, "GET", "/v1/me", "", cookie)
	if status != http.StatusOK {
		t.Fatalf("me with the cookie: %d %s", status, body)
	}
	var me struct {
		Role string `json:"role"`
	}
	if err := json.Unmarshal([]byte(body), &me); err != nil || me.Role != "viewer" {
		t.Fatalf("me is not the viewer (%v): %s", err, body)
	}
	if status, _, body := consoleDo(t, "POST", "/v1/models:validate", "{}", cookie); status != http.StatusForbidden {
		t.Fatalf("a viewer validated a model: %d %s", status, body)
	}

	if status, _, body := consoleDo(t, "DELETE", "/v1/session", "", cookie); status != http.StatusNoContent {
		t.Fatalf("sign out: %d %s", status, body)
	}
	if status, _, _ := consoleDo(t, "GET", "/v1/me", "", cookie); status != http.StatusUnauthorized {
		t.Fatalf("the cookie still works after signing out: %d", status)
	}
}
