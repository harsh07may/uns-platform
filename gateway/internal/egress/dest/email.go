package dest

import (
	"context"
	"errors"
	"fmt"
	"html"
	"log/slog"
	"regexp"
	"strings"
	"time"

	"github.com/wneessen/go-mail"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
)

// mailbox sends notices of alarms to people by way of a mail server.
type mailbox struct {
	settings *contracts.EmailDestination
	options  []mail.Option
	password string

	// got is who has which notices of a batch that did not reach everybody.
	// The batch comes again, and they should not get it twice.
	got map[string]map[string]bool

	// failing is since when an address has not worked, for those that might
	// again.
	failing map[string]time.Time
}

// patience is how long new alarms for everybody else may be held up by one
// address. A server that has not heard of us before often says to come back in
// some minutes.
const patience = 15 * time.Minute

func openEmail(s *contracts.EmailDestination, password string) (egress.Destination, error) {
	tlsConfig, err := trust(s.Host, s.CaCertificate)
	if err != nil {
		return nil, err
	}
	options := []mail.Option{
		mail.WithPort(s.Port), mail.WithTimeout(connectLimitSeconds * time.Second), mail.WithTLSConfig(tlsConfig),
	}
	switch {
	case s.AllowUnencrypted:
		options = append(options, mail.WithTLSPolicy(mail.NoTLS))
	case s.Security == contracts.EmailDestinationSecurityTls:
		options = append(options, mail.WithSSL())
	default:
		options = append(options, mail.WithTLSPolicy(mail.TLSMandatory))
	}
	if name := deref(s.Username); name != "" {
		options = append(options, mail.WithSMTPAuth(mail.SMTPAuthAutoDiscover),
			mail.WithUsername(name), mail.WithPassword(password))
	}
	return &mailbox{settings: s, options: options, password: password, got: map[string]map[string]bool{},
		failing: map[string]time.Time{}}, nil
}

func (m *mailbox) Close() {}

// Check sends everybody a mail: a server that lets us sign in can still refuse
// the sender, or one of the addresses.
func (m *mailbox) Check(ctx context.Context) error {
	const text = "This is a test. Alarms can be sent to this address."
	letters := make([]*mail.Msg, 0, len(m.settings.To))
	for _, to := range m.settings.To {
		letter, err := m.letter(to, "Test: alarms can be sent here", text, "<p>"+text+"</p>")
		if err != nil {
			return err
		}
		letters = append(letters, letter)
	}
	if err := m.send(ctx, letters); err != nil {
		return err
	}
	var wrong []string
	for i, letter := range letters {
		if err := letter.SendError(); err != nil && !letter.IsDelivered() {
			wrong = append(wrong, m.settings.To[i]+": "+m.quiet(err))
		}
	}
	if wrong != nil {
		return errors.New(strings.Join(wrong, "; "))
	}
	return nil
}

func (m *mailbox) Send(ctx context.Context, batch []egress.Message) error {
	notices, err := egress.ReadNotices(batch)
	if err != nil {
		return err
	}
	var letters []*mail.Msg
	var to []string
	var none error // of the addresses that are none
	served := 0    // who has everything already
	for _, address := range m.settings.To {
		var news []egress.Notice
		for _, n := range notices {
			if !m.got[address][name(n)] {
				news = append(news, n)
			}
		}
		if len(news) == 0 {
			served++
			continue
		}
		text, page := bodies(news)
		letter, err := m.letter(address, subject(news), text, page)
		if err != nil {
			none = m.trouble(err, address)
			slog.Warn("nobody can be told at an address", "error", none)
			continue
		}
		letters, to = append(letters, letter), append(to, address)
	}
	if err := m.send(ctx, letters); err != nil {
		return err
	}

	// refused: every address was, and it was the mail that was.
	var again, refused error
	refused = none
	delivered := served > 0
	var late []string // again, for longer than the others should wait
	for i, letter := range letters {
		err := letter.SendError()
		var why *mail.SendError
		switch {
		case letter.IsDelivered(): // whatever went wrong after that
			delivered = true
			delete(m.failing, to[i])
		case !errors.As(err, &why) || why.IsTemp() || why.ErrorCode() < 500:
			if m.failing[to[i]].IsZero() {
				m.failing[to[i]] = time.Now()
			}
			if time.Since(m.failing[to[i]]) >= patience {
				late = append(late, to[i])
				refused = m.trouble(err, to[i])
			} else {
				again = m.trouble(err, to[i])
			}
			continue
		case why.Reason == mail.ErrSMTPRcptTo:
			// The others should not wait for an address that is wrong. Trying
			// the destination says which one it is.
			slog.Warn("a mail server refused an address", "error", m.trouble(err, to[i]))
			if refused == nil {
				refused = m.trouble(err, to[i])
			}
		case why.Reason == mail.ErrSMTPMailFrom:
			again = m.trouble(err, to[i])
			continue
		default:
			refused = egress.Refused{Err: m.trouble(err, to[i])}
		}
		if m.got[to[i]] == nil {
			m.got[to[i]] = map[string]bool{}
		}
		for _, n := range notices {
			m.got[to[i]][name(n)] = true
		}
	}
	if again != nil {
		return again
	}
	if !delivered {
		return refused
	}
	clear(m.got)
	if len(late) > 0 {
		slog.Warn("alarms go on without an address that keeps failing", "addresses", len(late), "error", refused)
	}
	return nil
}

func name(n egress.Notice) string { return fmt.Sprint(n.ID, n.State) }

// send takes all letters on one connection. What becomes of each is on it.
func (m *mailbox) send(ctx context.Context, letters []*mail.Msg) error {
	if len(letters) == 0 {
		return nil
	}
	client, err := mail.NewClient(m.settings.Host, m.options...)
	if err != nil {
		return err
	}
	if err := client.DialWithContext(ctx); err != nil {
		return errors.New(m.quiet(err))
	}
	defer client.Close()
	// Without this the library would go on past the time there is.
	stop := context.AfterFunc(ctx, func() { _ = client.Close() })
	defer stop()
	err = client.Send(letters...)
	for _, letter := range letters {
		if letter.IsDelivered() || letter.HasSendError() {
			return nil
		}
	}
	return err
}

func (m *mailbox) letter(to, subject, text, page string) (*mail.Msg, error) {
	letter := mail.NewMsg()
	if err := letter.From(m.settings.From); err != nil {
		return nil, errors.New("the address it comes from is not an email address")
	}
	if err := letter.To(to); err != nil {
		return nil, fmt.Errorf("%s is not an email address", to)
	}
	letter.Subject(subject)
	letter.SetDate()
	letter.SetMessageID()
	letter.SetBodyString(mail.TypeTextPlain, text)
	letter.AddAlternativeString(mail.TypeTextHTML, page)
	return letter, nil
}

// trouble is an error for everybody who may see how a route is doing, which is
// not everybody who may see people's addresses.
func (m *mailbox) trouble(err error, address string) error {
	said := m.quiet(err)
	for _, a := range append([]string{address}, m.settings.To...) {
		said = strings.ReplaceAll(said, a, "…")
	}
	return errors.New(said)
}

// affected is what the library adds to a server's answer: a list of who and an
// id that say nothing to the person who reads this.
var affected = regexp.MustCompile(`, affected (recipient\(s\)|message ID): .*`)

func (m *mailbox) quiet(err error) string {
	said := affected.ReplaceAllString(err.Error(), "")
	if m.password != "" {
		said = strings.ReplaceAll(said, m.password, "…")
	}
	return said
}

func subject(notices []egress.Notice) string {
	if len(notices) == 1 {
		return notices[0].Label() + " · " + notices[0].What()
	}
	began := 0
	for _, n := range notices {
		if !n.Over() {
			began++
		}
	}
	over, at := len(notices)-began, " at "+notices[0].Site
	switch {
	case over == 0:
		return fmt.Sprintf("%d alarms%s", began, at)
	case began == 0:
		return fmt.Sprintf("%d alarms are over%s", over, at)
	case began == 1:
		return fmt.Sprintf("1 alarm, and %d over%s", over, at)
	}
	return fmt.Sprintf("%d alarms, and %d over%s", began, over, at)
}

func bodies(notices []egress.Notice) (text, page string) {
	colours := map[string]string{"CRITICAL": "#b42318", "WARNING": "#93590a", "INFO": "#175cd3", "OVER": "#067647"}
	var t, p strings.Builder
	p.WriteString(`<table cellpadding="6" style="font-family:sans-serif;font-size:14px;border-collapse:collapse">`)
	for _, n := range notices {
		fmt.Fprintln(&t, n)
		fmt.Fprintf(&p, `<tr style="border-bottom:1px solid #ddd"><td style="color:%s"><b>%s</b></td><td>%s</td><td style="color:#555">%s</td></tr>`,
			colours[n.Label()], n.Label(), html.EscapeString(n.What()), html.EscapeString(n.When()))
	}
	p.WriteString("</table>")
	fmt.Fprintf(&t, "\n%s\n", notices[0].Site)
	fmt.Fprintf(&p, `<p style="font-family:sans-serif;font-size:12px;color:#555">%s</p>`, html.EscapeString(notices[0].Site))
	return t.String(), p.String()
}
