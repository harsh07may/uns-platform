//go:build e2e

// The basic pipeline: a scripted OPC UA server through the gateway, the
// broker and the historian into TimescaleDB, with the values arriving intact.
package e2e

import (
	"context"
	"testing"
	"time"
)

// TestEndToEndBasic is the shortest statement of what this plan builds: deploy
// a configuration, and the scripted tags appear in the database with the
// values the scenario set.
func TestEndToEndBasic(t *testing.T) {
	deployConfig(t, nextRevision(), "basic.json")

	// Every scripted tag reaches the database.
	for _, tag := range scenarioTags(t, "basic.json") {
		topic := rawPrefix + encodeNodeID(tag)
		waitFor(t, 60*time.Second, "rows for "+tag, func() bool {
			return rowCount(t, topic) > 0
		})
	}

	// And the values match the script rather than merely being present.
	conn := connectDB(t)
	ctx := context.Background()

	var running []bool
	rows, err := conn.Query(ctx, `
		SELECT DISTINCT s.num FROM samples s JOIN topics t ON t.id = s.topic_id
		WHERE t.topic = $1 AND s.num IS NOT NULL`,
		rawPrefix+encodeNodeID("ns=2;s=Machine.Running"))
	if err != nil {
		t.Fatalf("read Machine.Running: %v", err)
	}
	for rows.Next() {
		var num float64
		if err := rows.Scan(&num); err != nil {
			t.Fatalf("scan: %v", err)
		}
		running = append(running, num != 0)
	}
	rows.Close()
	if len(running) == 0 {
		t.Fatal("Machine.Running stored no values")
	}
	// The script toggles it, so both states must be present and nothing else.
	// Collecting the values and then only checking the slice was non-empty --
	// which is what this did -- is the same test as "rows exist", and the
	// comment above claims more than that.
	var sawTrue, sawFalse bool
	for _, v := range running {
		if v {
			sawTrue = true
		} else {
			sawFalse = true
		}
	}
	if !sawTrue || !sawFalse {
		t.Errorf("Machine.Running stored %v; the script toggles it, so both "+
			"true and false must appear", running)
	}

	var state string
	err = conn.QueryRow(ctx, `
		SELECT s.txt FROM samples s JOIN topics t ON t.id = s.topic_id
		WHERE t.topic = $1 AND s.txt IS NOT NULL ORDER BY s.time DESC LIMIT 1`,
		rawPrefix+encodeNodeID("ns=2;s=Machine.State")).Scan(&state)
	if err != nil {
		t.Fatalf("read Machine.State: %v", err)
	}
	if state != "Idle" && state != "Running" {
		t.Errorf("Machine.State stored %q, want one of the scripted values", state)
	}
}

// TestEndToEndKeepsLargeIntegersExact is the whole point of the num_i64
// column, checked through every hop: the scenario's part count is 2^53+1, a
// value no double can hold, and it has to read back from the database as the
// scenario set it.
func TestEndToEndKeepsLargeIntegersExact(t *testing.T) {
	deployConfig(t, nextRevision(), "basic.json")
	topic := rawPrefix + encodeNodeID("ns=2;s=Machine.PartCount")

	waitFor(t, 60*time.Second, "part count rows", func() bool {
		return rowCount(t, topic) > 0
	})

	conn := connectDB(t)
	rows, err := conn.Query(context.Background(), `
		SELECT DISTINCT s.num_i64 FROM samples s JOIN topics t ON t.id = s.topic_id
		WHERE t.topic = $1 AND s.num_i64 IS NOT NULL ORDER BY s.num_i64`, topic)
	if err != nil {
		t.Fatalf("read the part count: %v", err)
	}
	defer rows.Close()

	var stored []int64
	for rows.Next() {
		var v int64
		if err := rows.Scan(&v); err != nil {
			t.Fatalf("scan: %v", err)
		}
		stored = append(stored, v)
	}
	if len(stored) == 0 {
		t.Fatal("the part count stored no exact value; num_i64 is empty")
	}

	// basic.json scripts 9007199254740993 and 9007199254740994.
	wanted := map[int64]bool{9007199254740993: true, 9007199254740994: true}
	for _, v := range stored {
		if !wanted[v] {
			t.Errorf("stored part count %d is not one of the scripted values", v)
		}
	}

	// And the double column cannot hold them, which is why num_i64 exists.
	var approx float64
	err = conn.QueryRow(context.Background(), `
		SELECT s.num FROM samples s JOIN topics t ON t.id = s.topic_id
		WHERE t.topic = $1 AND s.num_i64 = $2 LIMIT 1`,
		topic, int64(9007199254740993)).Scan(&approx)
	if err != nil {
		t.Fatalf("read the approximate value: %v", err)
	}
	if int64(approx) == 9007199254740993 {
		t.Error("num held 2^53+1 exactly; if a double can now do that, " +
			"this test no longer shows why num_i64 exists")
	}
}

// TestUnsupportedNodeIDsSurvive checks the topic encoding end to end: node ids
// with MQTT-reserved characters must reach the database identifiable.
func TestOddNodeIDsReachTheDatabase(t *testing.T) {
	useScenario(t, "odd-node-ids.json")
	deployConfig(t, nextRevision(), "odd-node-ids.json")

	for _, tag := range scenarioTags(t, "odd-node-ids.json") {
		topic := rawPrefix + encodeNodeID(tag)
		waitFor(t, 60*time.Second, "rows for "+tag, func() bool {
			return rowCount(t, topic) > 0
		})
	}
}
