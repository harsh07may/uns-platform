package dest

import (
	"bufio"
	"context"
	"crypto/tls"
	"encoding/base64"
	"encoding/pem"
	"fmt"
	"net"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
)

// mailServer is as much of one as it takes.
type mailServer struct {
	addr *net.TCPAddr
	ca   string
	tls  *tls.Config
	// direct is encrypted from the start; otherwise starttls is offered or not.
	direct, starttls bool

	mu     sync.Mutex
	answer map[string]string // by address, to RCPT
	mails  []string          // "to: subject"
	bodies []string
	heard  []string // what came before encryption
	logins []string
}

func newMailServer(t *testing.T, direct, starttls bool) *mailServer {
	t.Helper()
	h := httptest.NewTLSServer(nil) // for its certificate, which is for 127.0.0.1
	h.Close()
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = l.Close() })
	s := &mailServer{
		addr: l.Addr().(*net.TCPAddr), direct: direct, starttls: starttls, answer: map[string]string{},
		ca:  string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: h.Certificate().Raw})),
		tls: &tls.Config{Certificates: h.TLS.Certificates},
	}
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			go s.serve(c)
		}
	}()
	return s
}

func (s *mailServer) serve(c net.Conn) {
	defer func() { _ = c.Close() }()
	encrypted := s.direct
	if s.direct {
		c = tls.Server(c, s.tls)
	}
	r := bufio.NewReader(c)
	say := func(line string) { fmt.Fprint(c, line+"\r\n") }
	say("220 mail")
	var to string
	for {
		line, err := r.ReadString('\n')
		if err != nil {
			return
		}
		line = strings.TrimSpace(line)
		verb, _, _ := strings.Cut(strings.ToUpper(line), " ")
		s.mu.Lock()
		if !encrypted {
			s.heard = append(s.heard, verb)
		}
		s.mu.Unlock()
		switch verb {
		case "EHLO", "HELO":
			say("250-mail")
			if s.starttls && !encrypted {
				say("250-STARTTLS")
			}
			say("250-AUTH PLAIN")
			say("250 8BITMIME")
		case "STARTTLS":
			say("220 go on")
			c = tls.Server(c, s.tls)
			r, encrypted = bufio.NewReader(c), true
		case "AUTH":
			b, _ := base64.StdEncoding.DecodeString(line[strings.LastIndex(line, " ")+1:])
			s.mu.Lock()
			s.logins = append(s.logins, strings.ReplaceAll(string(b), "\x00", ":"))
			s.mu.Unlock()
			say("235 welcome")
		case "RCPT":
			to = line[strings.Index(line, "<")+1 : strings.Index(line, ">")]
			s.mu.Lock()
			answer := s.answer[to]
			s.mu.Unlock()
			if answer == "" {
				answer = "250 ok"
			}
			say(answer)
		case "DATA":
			say("354 go on")
			var body strings.Builder
			subject := ""
			for {
				line, err := r.ReadString('\n')
				if err != nil {
					return
				}
				if line == ".\r\n" {
					break
				}
				if after, found := strings.CutPrefix(line, "Subject: "); found {
					subject = strings.TrimSpace(after)
				}
				body.WriteString(line)
			}
			s.mu.Lock()
			s.mails = append(s.mails, to+": "+subject)
			s.bodies = append(s.bodies, body.String())
			s.mu.Unlock()
			say("250 ok")
		case "QUIT":
			say("221 bye")
			return
		default:
			say("250 ok")
		}
	}
}

func (s *mailServer) sent() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	mails := slices.Clone(s.mails)
	s.mails = nil
	return mails
}

func (s *mailServer) opened(t *testing.T, change func(*contracts.EmailDestination)) egress.Destination {
	t.Helper()
	key, _, password := sealed(t)
	name := "uns"
	e := contracts.EmailDestination{Host: "127.0.0.1", Port: s.addr.Port, Security: contracts.EmailDestinationSecurityStarttls,
		From: "UNS <uns@plant.example>", To: []string{"ann@plant.example"}, CaCertificate: &s.ca,
		Username: &name, PasswordSealed: &password}
	if s.direct {
		e.Security = contracts.EmailDestinationSecurityTls
	}
	if change != nil {
		change(&e)
	}
	d, err := Open(contracts.Destination{Key: "d1", Kind: contracts.DestinationKindEmail, Email: &e}, contracts.RouteFormatEnvelope, key)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(d.Close)
	return d
}

func alarm(id int, message string) egress.Message {
	return egress.Message{Topic: egress.AlarmTopic, Payload: fmt.Appendf(nil,
		`{"id":%d,"state":"began","site":"plant-1","about":"tag","subject":"a","severity":"critical","message":%q,"began_at":"2026-12-29T10:02:00Z","late":false}`,
		id, message)}
}

func TestAPasswordIsSaidOnlyAfterEncryption(t *testing.T) {
	_, password, _ := sealed(t)
	for name, direct := range map[string]bool{"starttls": false, "tls": true} {
		s := newMailServer(t, direct, true)
		if err := s.opened(t, nil).Send(context.Background(), []egress.Message{alarm(1, "hot")}); err != nil {
			t.Errorf("%s: %v", name, err)
		}
		if want := []string{":uns:" + password}; !slices.Equal(s.logins, want) {
			t.Errorf("%s: signed in as %q", name, s.logins)
		}
		if slices.Contains(s.heard, "AUTH") || slices.Contains(s.heard, "MAIL") {
			t.Errorf("%s: said in the open: %v", name, s.heard)
		}
	}
	s := newMailServer(t, false, false)
	if err := s.opened(t, nil).Send(context.Background(), []egress.Message{alarm(1, "hot")}); err == nil {
		t.Error("a server that cannot encrypt was sent a mail")
	}
	if slices.Contains(s.heard, "AUTH") || len(s.sent()) != 0 {
		t.Errorf("said in the open: %v", s.heard)
	}
	open := func(e *contracts.EmailDestination) { e.AllowUnencrypted, e.Username, e.PasswordSealed = true, nil, nil }
	if err := s.opened(t, open).Send(context.Background(), []egress.Message{alarm(1, "hot")}); err != nil || len(s.sent()) != 1 {
		t.Errorf("somebody accepted that: %v", err)
	}
}

func TestOneMailForABatchAndNoHeaderFromAMessage(t *testing.T) {
	s := newMailServer(t, true, false)
	d := s.opened(t, nil)
	if err := d.Send(context.Background(), []egress.Message{alarm(1, "hot\r\nBcc: eve@evil.example"), alarm(2, "<b>cold</b>")}); err != nil {
		t.Fatal(err)
	}
	if err := d.Send(context.Background(), []egress.Message{alarm(3, "hot\r\nBcc: eve@evil.example")}); err != nil {
		t.Fatal(err)
	}
	if got := s.sent(); len(got) != 2 || got[0] != "ann@plant.example: 2 alarms at plant-1" {
		t.Errorf("sent %q", got)
	}
	for _, body := range s.bodies {
		head, _, _ := strings.Cut(body, "\r\n\r\n")
		_, page, _ := strings.Cut(body, "text/html")
		if strings.Contains(head, "\nBcc") || page == "" || strings.Contains(page, "<b>cold") {
			t.Errorf("a message got out of its place:\n%s", body)
		}
	}
}

// Everybody else gets it, and nobody twice.
func TestOneAddressThatDoesNotWork(t *testing.T) {
	s := newMailServer(t, true, false)
	d := s.opened(t, func(e *contracts.EmailDestination) { e.To = []string{"ann@p.example", "bob@p.example", "cy@p.example"} })
	batch := []egress.Message{alarm(1, "hot")}
	who := func() string {
		var to []string
		for _, m := range s.sent() {
			to = append(to, m[:strings.Index(m, "@")])
		}
		return strings.Join(to, " ")
	}
	set := func(address, answer string) {
		s.mu.Lock()
		defer s.mu.Unlock()
		s.answer[address] = answer
	}

	set("bob@p.example", "451 bob@p.example: later")
	if err := d.Send(context.Background(), batch); err == nil || isRefused(err) || strings.Contains(err.Error(), "bob") {
		t.Errorf("for now it does not work: %v", err)
	}
	if got := who(); got != "ann cy" {
		t.Errorf("sent to %s", got)
	}
	// Another alarm came meanwhile. Bob gets both, and the others the new one.
	set("bob@p.example", "")
	if err := d.Send(context.Background(), append(batch, alarm(2, "cold"))); err != nil {
		t.Error(err)
	}
	if got := who(); got != "ann bob cy" {
		t.Errorf("then to %s", got)
	}

	set("bob@p.example", "550 no such user")
	if err := d.Send(context.Background(), []egress.Message{alarm(3, "hot")}); err != nil {
		t.Errorf("a wrong address holds up the others: %v", err)
	}
	if got := who(); got != "ann cy" {
		t.Errorf("sent to %s", got)
	}
	if err := d.Check(context.Background()); err == nil || !strings.Contains(err.Error(), "bob@p.example") || !strings.Contains(err.Error(), "no such user") {
		t.Errorf("trying it does not say which is wrong: %v", err)
	}
	for _, a := range []string{"ann", "cy"} {
		set(a+"@p.example", "550 no")
	}
	if err := d.Send(context.Background(), []egress.Message{alarm(4, "hot")}); err == nil || isRefused(err) {
		t.Errorf("nobody got it: %v", err)
	}
}

// A mailbox that is full for days must not keep the others from new alarms.
func TestAnAddressThatKeepsFailingIsNotWaitedForForEver(t *testing.T) {
	s := newMailServer(t, true, false)
	d := s.opened(t, func(e *contracts.EmailDestination) {
		e.To = []string{"ann@p.example", "bob@p.example", "typo..x@p.example"}
	})
	s.answer["bob@p.example"] = "452 mailbox full"
	send := func(id int) error { return d.Send(context.Background(), []egress.Message{alarm(id, "hot")}) }
	if err := send(1); err == nil {
		t.Error("it has not been tried for long yet")
	}
	if got := s.sent(); len(got) != 1 {
		t.Errorf("an address that is none kept the others from theirs: %v", got)
	}
	d.(*mailbox).failing["bob@p.example"] = time.Now().Add(-patience)
	for id := 1; id <= 2; id++ {
		if err := send(id); err != nil {
			t.Errorf("alarm %d still waits for one mailbox: %v", id, err)
		}
	}
	if got := s.sent(); len(got) != 1 {
		t.Errorf("the second alarm: %v", got)
	}

	// With nobody else to tell there is nothing to hurry for.
	alone := s.opened(t, func(e *contracts.EmailDestination) { e.To = []string{"bob@p.example"} })
	alone.(*mailbox).failing["bob@p.example"] = time.Now().Add(-patience)
	if err := alone.Send(context.Background(), []egress.Message{alarm(1, "hot")}); err == nil || isRefused(err) {
		t.Errorf("nobody got it: %v", err)
	}
}
