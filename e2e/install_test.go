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
	cmd.Env = append(os.Environ(), "UNS_PORT=18088", "SITE=plant-1")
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
	// certificate and the key to its devices' passwords, and nothing else: no
	// CA key, no other password, no other identity.
	if got := strings.Fields(install(t, "exec", "-T", "edge", "ls", "-A", "/secrets")); strings.Join(got, " ") != "ca.crt password-key tls.crt tls.key" {
		t.Errorf("edge can see %v, want only what is its own", got)
	}

	// egress connects to addresses people type in, so what it can reach by
	// itself is the broker and nothing else of ours.
	if got := strings.Fields(install(t, "exec", "-T", "egress", "ls", "-A", "/secrets")); strings.Join(got, " ") != "ca.crt password-key tls.crt tls.key" {
		t.Errorf("egress can see %v, want only what is its own", got)
	}
	// alarms makes no connection of its own out of the plant and opens no
	// stored password.
	if got := strings.Fields(install(t, "exec", "-T", "alarms", "ls", "-A", "/secrets")); strings.Join(got, " ") != "ca.crt db-password tls.crt tls.key" {
		t.Errorf("alarms can see %v, want only what is its own", got)
	}
	finds := install(t, "exec", "-T", "egress", "sh", "-c",
		"for h in mosquitto timescale control edge web; do getent hosts $h >/dev/null && echo $h; done; true")
	if got := strings.Fields(finds); strings.Join(got, " ") != "mosquitto" {
		t.Errorf("egress finds %v by name, want only the broker", got)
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
		Lines    []any
	}
	if err := json.Unmarshal(call(person, "GET", "/v1/overview", "", 200), &overview); err != nil {
		t.Fatal(err)
	}
	if overview.Readings == nil || overview.Lines == nil || len(overview.Readings) != 0 || len(overview.Lines) != 0 {
		t.Errorf("a new install must be empty, has %d readings and %d lines", len(overview.Readings), len(overview.Lines))
	}

	// A device added in the console reaches the runtime that came with the
	// install, and the runtime answers for it: its certificate, the broker's
	// rule for it and its name all have to agree. Nothing listens at this
	// address, so the answer is that the device is not connected. That is still
	// its answer, and only `edge` can give it.
	call(person, "POST", "/v1/connections", `{"name":"Press 1","protocol":"modbus_tcp",
		"settings":{"host":"127.0.0.1","port":502,"unit_id":1,"poll_interval_ms":1000,"timeout_ms":500},
		"signals":[{"address":"tonnage","name":"Tonnage","unit":"t",
			"register":{"area":"holding_register","address":100,"type":"int32","word_order":"big"}}]}`, 201)
	press := func() string {
		var got struct {
			Connections []struct {
				Key    string
				Status struct{ State string }
			}
		}
		if err := json.Unmarshal(call(person, "GET", "/v1/connections", "", 200), &got); err != nil {
			t.Fatal(err)
		}
		if len(got.Connections) != 1 || got.Connections[0].Key != "press_1" {
			t.Fatalf("want the one connection press_1, got %+v", got.Connections)
		}
		return got.Connections[0].Status.State
	}
	for deadline := time.Now().Add(time.Minute); press() != "not_connected"; time.Sleep(500 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("the runtime never answered for its device: %s", call(person, "GET", "/v1/connections", "", 200))
		}
	}

	// A device can be tried before it is saved. This goes to the runtime and
	// back, with a password only the runtime can open: were the two keys not
	// the same, the reason given would be the password and not the address.
	tried := call(person, "POST", "/v1/connections:test", `{"protocol":"opcua","password":"typed by a person",
		"settings":{"endpoint":"opc.tcp://127.0.0.1:1","security_policy":"None","security_mode":"None",
		"username":"reader","allow_unencrypted":true}}`, 200)
	if !bytes.Contains(tried, []byte(`"ok":false`)) || !bytes.Contains(tried, []byte("refused")) {
		t.Errorf("nothing listens there, and testing it said %s", tried)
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
	call(person, "POST", "/v1/lines/revisions", `{"revision":"line1-a","root":"plant-1/hall/line1","attributes":[{
		"id":1,"path":"plant-1/hall/line1/press/state/tonnage","raw_topic":"raw/edge/press_1/tonnage",
		"gateway":"edge","source":"press_1","kind":"integer"}]}`, 201)
	call(person, "POST", "/v1/lines/revisions/line1-a/activate", "", 200)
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
	for deadline := time.Now().Add(time.Minute); press() != "not_connected"; time.Sleep(500 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal("the runtime lost its device across a restart")
		}
	}

	// A database that restarts takes everybody's connection with it. The
	// console has to come back without anybody restarting anything else.
	install(t, "restart", "timescale")
	for deadline := time.Now().Add(2 * time.Minute); ; time.Sleep(time.Second) {
		resp, err := person.Get(installURL + "/v1/lines")
		if err == nil {
			resp.Body.Close()
			if resp.StatusCode == http.StatusOK {
				break
			}
		}
		if time.Now().After(deadline) {
			t.Fatalf("the console never came back after the database did: %v %v", resp, err)
		}
	}

	// The whole of it goes into one file, and an empty install becomes it: the
	// people with their passwords, the device and the line, running.
	file := call(person, "POST", "/v1/backup", `{"passphrase":"a long passphrase"}`, 200)
	remove()
	install(t, "up", "-d", "--wait")
	jar, _ = cookiejar.New(nil)
	person = &http.Client{Jar: jar, Timeout: 20 * time.Second}
	call(person, "POST", "/v1/backup:restore",
		`{"passphrase":"a long passphrase","backup":`+string(file)+`}`, 200)
	call(person, "POST", "/v1/session", `{"email":"first@example.com","password":"correct horse battery"}`, 204)
	for deadline := time.Now().Add(time.Minute); press() != "not_connected" || line() != "line1-a"; time.Sleep(500 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("what was restored does not run: %s %s",
				call(person, "GET", "/v1/connections", "", 200), call(person, "GET", "/v1/lines", "", 200))
		}
	}
}
