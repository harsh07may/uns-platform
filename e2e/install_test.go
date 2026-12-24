//go:build install

// The clean install: what somebody with Docker and this repository gets from
// the one command in the README. It runs the product alone, with none of the
// test stack, in a compose project and on a port of its own, so it can run
// beside either a real install or the test stack and touch neither.
package e2e

import (
	"bytes"
	"encoding/json"
	"io"
	"net/http"
	"net/http/cookiejar"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"
)

const (
	installProject = "uns-install-test"
	installURL     = "http://localhost:18088"
)

func install(t *testing.T, args ...string) string {
	t.Helper()
	cmd := exec.Command("docker", append([]string{"compose",
		"-f", "../deploy/compose.yml", "-p", installProject}, args...)...)
	// Set rather than inherited, so a developer's deploy/.env cannot decide
	// what this test installs.
	cmd.Env = append(os.Environ(), "UNS_PORT=18088", "SITE=plant-1", "ALLOW_UNENCRYPTED_DEVICES=0")
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("docker compose %s: %v\n%s", strings.Join(args, " "), err, out)
	}
	return string(out)
}

func TestCleanInstall(t *testing.T) {
	remove := func() { install(t, "down", "-v", "--remove-orphans") }
	remove()
	t.Cleanup(remove)
	t.Cleanup(func() {
		if t.Failed() {
			t.Log(install(t, "logs", "--tail", "40"))
		}
	})

	// --wait fails unless every service becomes healthy.
	install(t, "up", "-d", "--build", "--wait")

	// The runtime faces the plant network. Broken into, it must hold its own
	// certificate and nothing else: no CA key, password or other identity.
	if got := strings.Fields(install(t, "exec", "-T", "edge", "ls", "-A", "/secrets")); strings.Join(got, " ") != "ca.crt tls.crt tls.key" {
		t.Errorf("edge can see %v, want only its own certificate", got)
	}

	jar, _ := cookiejar.New(nil)
	person := &http.Client{Jar: jar, Timeout: 20 * time.Second}
	call := func(c *http.Client, method, path, body string, want int) []byte {
		t.Helper()
		req, err := http.NewRequest(method, installURL+path, bytes.NewBufferString(body))
		if err != nil {
			t.Fatal(err)
		}
		if body != "" {
			req.Header.Set("Content-Type", "application/json")
		}
		resp, err := c.Do(req)
		if err != nil {
			t.Fatalf("%s %s: %v", method, path, err)
		}
		defer resp.Body.Close()
		got, _ := io.ReadAll(resp.Body)
		if resp.StatusCode != want {
			t.Fatalf("%s %s: %d, want %d: %s", method, path, resp.StatusCode, want, got)
		}
		return got
	}

	if page := call(person, "GET", "/", "", 200); !bytes.Contains(page, []byte("<div id=\"root\">")) {
		t.Errorf("the console's page is not the console: %s", page)
	}
	if got := strings.TrimSpace(string(call(person, "GET", "/v1/setup", "", 200))); got != `{"needed":true}` {
		t.Fatalf("a new install must ask for its first administrator, said %s", got)
	}

	// The test stack's fixed token must not open a product.
	req, _ := http.NewRequest("GET", installURL+"/v1/overview", nil)
	req.Header.Set("Authorization", "Bearer local-development-token")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusUnauthorized {
		t.Errorf("the development token answered %d on a product install, want 401", resp.StatusCode)
	}

	call(person, "POST", "/v1/setup", `{"email":"first@example.com","name":"First","password":"correct horse battery"}`, 201)
	var overview struct {
		Site     string
		Readings []any
		Models   []any
	}
	if err := json.Unmarshal(call(person, "GET", "/v1/overview", "", 200), &overview); err != nil {
		t.Fatal(err)
	}
	if overview.Readings == nil || overview.Models == nil || len(overview.Readings) != 0 || len(overview.Models) != 0 {
		t.Errorf("a new install must be empty, has %d readings and %d models", len(overview.Readings), len(overview.Models))
	}

	// The runtime that came with the install receives a configuration and
	// answers for it: its certificate, the broker's rule for it and its name all
	// have to agree. Nothing listens at this address, so its answer, 20 s later,
	// is that the source did not connect. That is still its answer, and only
	// `edge` can publish it.
	call(person, "PUT", "/v1/gateways/edge/config", `{"revision":1,"gateway_id":"edge","sources":[{
		"source_id":"press1","protocol":"modbus_tcp","modbus_tcp":{"host":"127.0.0.1","port":502,"unit_id":1,
		"poll_interval_ms":1000,"timeout_ms":500,"tags":[
		{"name":"tonnage","area":"holding_register","address":100,"type":"int32","word_order":"big"}]}}]}`, 202)
	reported := func() bool {
		var o struct {
			Gateways []struct {
				ID       string `json:"gateway_id"`
				Reported *int64 `json:"reported_revision"`
			}
		}
		if err := json.Unmarshal(call(person, "GET", "/v1/overview", "", 200), &o); err != nil {
			t.Fatal(err)
		}
		for _, g := range o.Gateways {
			if g.ID == "edge" && g.Reported != nil && *g.Reported == 1 {
				return true
			}
		}
		return false
	}
	for deadline := time.Now().Add(time.Minute); !reported(); time.Sleep(500 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("edge never reported revision 1: %s", call(person, "GET", "/v1/overview", "", 200))
		}
	}

	// A line drawn in the console runs without anybody restarting anything.
	line := func() string {
		var got struct {
			Lines []struct {
				Root    string
				Running []string
			}
		}
		if err := json.Unmarshal(call(person, "GET", "/v1/lines", "", 200), &got); err != nil {
			t.Fatal(err)
		}
		for _, l := range got.Lines {
			if l.Root == "plant-1/hall/line1" {
				return strings.Join(l.Running, ",")
			}
		}
		return ""
	}
	call(person, "POST", "/v1/models", `{"revision":"line1-a","root":"plant-1/hall/line1","attributes":[{
		"id":1,"path":"plant-1/hall/line1/press/state/tonnage","raw_topic":"raw/edge/press1/tonnage",
		"gateway":"edge","source":"press1","kind":"integer"}]}`, 201)
	call(person, "POST", "/v1/models/line1-a/activate", "", 200)
	for deadline := time.Now().Add(20 * time.Second); line() != "line1-a"; time.Sleep(500 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("the engine never took up an activated line: %s", call(person, "GET", "/v1/lines", "", 200))
		}
	}

	// Stopping and starting keeps the passwords, the people and the
	// configuration. A regenerated password would lock every service out here.
	install(t, "down")
	install(t, "up", "-d", "--wait")
	jar, _ = cookiejar.New(nil)
	person = &http.Client{Jar: jar, Timeout: 20 * time.Second}
	call(person, "POST", "/v1/session", `{"email":"first@example.com","password":"correct horse battery"}`, 204)
	for deadline := time.Now().Add(time.Minute); !reported(); time.Sleep(500 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal("edge lost its configuration across a restart")
		}
	}
}
