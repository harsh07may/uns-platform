package egress

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"uns/gateway/internal/contracts"
)

// AlarmTopic is where the alarms service says that an alarm began or is over.
const AlarmTopic = contracts.AlarmTopic

// Notice is one of those messages. The value stays as it was written.
type Notice struct {
	ID        int64           `json:"id"`
	State     string          `json:"state"`
	Site      string          `json:"site"`
	Severity  string          `json:"severity"`
	Message   string          `json:"message"`
	Value     json.RawMessage `json:"value"`
	Unit      string          `json:"unit"`
	BeganAt   time.Time       `json:"began_at"`
	EndedAt   *time.Time      `json:"ended_at"`
	EndReason string          `json:"end_reason"`
}

var errNoNotice = errors.New("this is not a notice of an alarm")

// ReadNotice takes a notice apart.
func ReadNotice(m Message) (Notice, error) {
	var n Notice
	if err := json.Unmarshal(m.Payload, &n); err != nil {
		return n, errNoNotice
	}
	if n.ID == 0 || n.State == "" || n.Message == "" || n.BeganAt.IsZero() || (n.Over() && n.EndedAt == nil) {
		return n, errNoNotice
	}
	return n, nil
}

// ReadNotices takes a batch apart. One that is not a notice is refused.
func ReadNotices(batch []Message) ([]Notice, error) {
	notices := make([]Notice, len(batch))
	for i, m := range batch {
		n, err := ReadNotice(m)
		if err != nil {
			return nil, Refused{Err: err}
		}
		notices[i] = n
	}
	return notices, nil
}

// Over says that the alarm ended.
func (n Notice) Over() bool { return n.State == "ended" }

// Label is the first word of a notice.
func (n Notice) Label() string {
	if n.Over() {
		return "OVER"
	}
	return strings.ToUpper(n.Severity)
}

// What is wrong, on one line whatever somebody typed.
func (n Notice) What() string {
	what := strings.Join(strings.Fields(n.Message), " ")
	if value := string(bytes.Trim(n.Value, `"`)); value != "" && value != "null" && !n.Over() {
		what += " (" + strings.TrimSpace(value+" "+n.Unit) + ")"
	}
	return what
}

// When it began, or how long it lasted.
func (n Notice) When() string {
	if !n.Over() {
		return "since " + n.BeganAt.UTC().Format("2 Jan 15:04 UTC")
	}
	when := "after " + lasted(n.EndedAt.Sub(n.BeganAt))
	if n.EndReason != "" {
		when += ", because " + n.EndReason
	}
	return when
}

func (n Notice) String() string { return n.Label() + " · " + n.What() + " · " + n.When() }

func lasted(d time.Duration) string {
	switch {
	case d < time.Minute:
		return fmt.Sprintf("%d s", int(d.Seconds()))
	case d < time.Hour:
		return fmt.Sprintf("%d min", int(d.Minutes()))
	case d < 24*time.Hour:
		return fmt.Sprintf("%d h %d min", int(d.Hours()), int(d.Minutes())%60)
	}
	return fmt.Sprintf("%d days %d h", int(d.Hours())/24, int(d.Hours())%24)
}

var severities = map[string]int{"info": 0, "warning": 1, "critical": 2}

// notifies says whether a route for alarms takes this message.
func notifies(r contracts.Route, m Message) bool {
	if m.Topic != AlarmTopic {
		return false
	}
	n, err := ReadNotice(m)
	if err != nil || (n.Over() && r.BeganOnly) {
		return false
	}
	return severities[n.Severity] >= severities[string(r.LeastSeverity)]
}

// textLimit keeps a message below what chat services take: Teams stops at
// 28 KB, and each line is wrapped in more than it says.
const (
	textLimit = 8 << 10
	lineLimit = 40
)

// Fitting is as many notices as one chat message holds, and what to say of the
// rest.
func Fitting(notices []Notice) (fit []Notice, rest string) {
	size := 0
	for i, n := range notices {
		size += len(n.String())
		if i > 0 && (size > textLimit || i == lineLimit) {
			return notices[:i], fmt.Sprintf("and %d more", len(notices)-i)
		}
	}
	return notices, ""
}

// Slack is a batch of notices as a Slack webhook takes it.
func Slack(notices []Notice) ([]byte, error) {
	// Unescaped, <!channel> in a tag's name would call everybody.
	escape := strings.NewReplacer("&", "&amp;", "<", "&lt;", ">", "&gt;")
	fit, rest := Fitting(notices)
	var lines []string
	for _, n := range fit {
		lines = append(lines, escape.Replace(n.String()))
	}
	if rest != "" {
		lines = append(lines, rest)
	}
	return SlackText(strings.Join(lines, "\n"))
}

// SlackText is text that is already escaped.
func SlackText(text string) ([]byte, error) {
	var b bytes.Buffer
	e := json.NewEncoder(&b)
	e.SetEscapeHTML(false)
	err := e.Encode(map[string]any{"text": text, "mrkdwn": false})
	return bytes.TrimSpace(b.Bytes()), err
}

type textRun struct {
	Type   string `json:"type"`
	Text   string `json:"text"`
	Weight string `json:"weight,omitempty"`
	Color  string `json:"color,omitempty"`
}

func run(text string) textRun { return textRun{Type: "TextRun", Text: text} }

// Teams is a batch of notices as a Teams workflow takes it.
func Teams(notices []Notice) ([]byte, error) {
	colours := map[string]string{"CRITICAL": "attention", "WARNING": "warning", "INFO": "accent", "OVER": "good"}
	fit, rest := Fitting(notices)
	var lines [][]textRun
	for _, n := range fit {
		label := textRun{Type: "TextRun", Text: n.Label(), Weight: "bolder", Color: colours[n.Label()]}
		lines = append(lines, []textRun{label, run(" · " + n.What() + " · " + n.When())})
	}
	if rest != "" {
		lines = append(lines, []textRun{run(rest)})
	}
	return teamsCard(lines)
}

// TeamsText is one line of text.
func TeamsText(text string) ([]byte, error) { return teamsCard([][]textRun{{run(text)}}) }

// teamsCard uses text runs because a card's ordinary text is markdown, where
// somebody's message could become a link.
func teamsCard(lines [][]textRun) ([]byte, error) {
	body := make([]map[string]any, len(lines))
	for i, line := range lines {
		body[i] = map[string]any{"type": "RichTextBlock", "inlines": line}
	}
	return json.Marshal(map[string]any{
		"type": "message",
		"attachments": []map[string]any{{
			"contentType": "application/vnd.microsoft.card.adaptive",
			"content": map[string]any{
				"$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
				"type":    "AdaptiveCard", "version": "1.4", "body": body,
				"msteams": map[string]any{"width": "Full"},
			},
		}},
	})
}
