package modbus

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"sort"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
)

const (
	backoffMin = 1 * time.Second
	backoffMax = 30 * time.Second
)

// Driver collects from Modbus TCP devices.
//
// It holds no gateway-wide settings. Modbus TCP has no authentication and no
// encryption anywhere in the protocol, so there is nothing GW_ALLOW_INSECURE
// could be asked about: gating it on that switch would refuse the only form
// the protocol has.
type Driver struct{}

// Protocol answers to the `protocol` discriminator in gateway-config.
func (Driver) Protocol() string { return "modbus_tcp" }

// Check says whether something accepts a connection there. It reads nothing:
// which registers a device has, only its manual knows, and reading one at a
// guess is not something to do to a machine that is running.
func (Driver) Check(ctx context.Context, req contracts.DiscoveryRequest) error {
	m := req.ModbusTcp
	if m == nil {
		return fmt.Errorf("source %s is not a modbus_tcp request", req.SourceId)
	}
	c, err := (&net.Dialer{}).DialContext(ctx, "tcp", net.JoinHostPort(m.Host, fmt.Sprint(m.Port)))
	if err != nil {
		return err
	}
	return c.Close()
}

// Run polls the device until ctx is done, reconnecting with backoff.
func (Driver) Run(
	ctx context.Context,
	cfg contracts.Source,
	out chan<- driver.Sample,
	state driver.StateFunc,
) error {
	if cfg.Protocol != contracts.SourceProtocolModbusTcp || cfg.ModbusTcp == nil {
		return fmt.Errorf("source %s is not a modbus_tcp source", cfg.SourceId)
	}
	m := cfg.ModbusTcp

	// Settings arrive from a decoded configuration, where go-jsonschema's
	// generated UnmarshalJSON has applied the schema's defaults. A struct
	// built in Go code instead would carry zeroes here -- port 0, a zero poll
	// interval, a zero block size -- so a zero is a sign the configuration did
	// not come through config.Parse, not something to paper over.
	for _, c := range []struct {
		field string
		value int
	}{
		{"port", m.Port},
		{"poll_interval_ms", m.PollIntervalMs},
		{"timeout_ms", m.TimeoutMs},
		{"max_registers_per_read", m.MaxRegistersPerRead},
	} {
		if c.value <= 0 {
			return fmt.Errorf(
				"source %s: %s is %d; settings must come from a parsed configuration, "+
					"which applies the schema's defaults",
				cfg.SourceId, c.field, c.value)
		}
	}

	blocks, err := plan(m)
	if err != nil {
		return fmt.Errorf("source %s: %w", cfg.SourceId, err)
	}

	sourceID := string(cfg.SourceId)
	interval := time.Duration(m.PollIntervalMs) * time.Millisecond
	timeout := time.Duration(m.TimeoutMs) * time.Millisecond

	backoff := backoffMin
	for {
		if ctx.Err() != nil {
			return nil
		}

		k, err := dial(m.Host, m.Port, byte(m.UnitId), timeout)
		if err != nil {
			// Reported from here, not only from the polling loop: a device
			// that never answers at all would otherwise never say anything,
			// and "source down, no reason" is not something an operator can
			// act on.
			state(sourceID, false, err.Error(), time.Now().UTC())
			slog.Warn("modbus connect failed",
				"source", sourceID, "host", m.Host, "port", m.Port,
				"retry_in", backoff.String(), "error", err)
			if !sleep(ctx, backoff) {
				return nil
			}
			backoff = next(backoff)
			continue
		}

		state(sourceID, true, "", time.Now().UTC())
		backoff = backoffMin

		err = pollUntilError(ctx, k, &blocks, sourceID, interval, out)
		_ = k.Close()

		if ctx.Err() != nil {
			return nil
		}

		// A device that stops answering is a disconnection, and the values it
		// last reported must not go on standing for the present. Nothing is
		// published here: the source is reported down, and the modelling
		// engine is what marks its tags stale. Re-publishing the last value,
		// or publishing it as bad, would both be the gateway inventing a
		// reading for a device it cannot reach.
		state(sourceID, false, err.Error(), time.Now().UTC())
		slog.Warn("modbus source disconnected",
			"source", sourceID, "host", m.Host,
			"retry_in", backoff.String(), "error", err)

		if !sleep(ctx, backoff) {
			return nil
		}
		backoff = next(backoff)
	}
}

// pollUntilError reads every block on each tick and returns the first
// transport error. It returns nil only when ctx is done.
func pollUntilError(
	ctx context.Context,
	k *conn,
	blocks *[]*block,
	sourceID string,
	interval time.Duration,
	out chan<- driver.Sample,
) error {
	ticker := time.NewTicker(interval)
	defer ticker.Stop()

	for {
		if err := pollOnce(ctx, k, blocks, sourceID, out); err != nil {
			return err
		}
		select {
		case <-ctx.Done():
			return nil
		case <-ticker.C:
		}
	}
}

// pollOnce reads every block once.
//
// A Modbus exception is not a transport error and does not end the poll: the
// device is answering, it is refusing this request. A block holding several
// tags is split into one-tag blocks and retried, because the usual cause is a
// hole in the address map inside a merged range -- and a block refused as a
// whole would otherwise take every tag in it down with it, including the ones
// the device would happily serve.
//
// blocks is a pointer because a split changes the plan: the refused block
// becomes its first tag's block and the rest are appended, permanently, so the
// cost of a device with an unmapped hole is one refused request once rather
// than every poll forever.
func pollOnce(
	ctx context.Context,
	k *conn,
	blocks *[]*block,
	sourceID string,
	out chan<- driver.Sample,
) error {
	// Indexed rather than ranged: a split appends to the slice, and the new
	// blocks are read in this same pass.
	for i := 0; i < len(*blocks); i++ {
		b := (*blocks)[i]
		if err := readBlock(ctx, k, b, sourceID, out); err != nil {
			var exc Exception
			if errors.As(err, &exc) {
				if extra := b.split(); len(extra) > 0 {
					slog.Warn("modbus block refused; reading its tags one at a time",
						"source", sourceID, "area", b.area,
						"start", b.start, "quantity", b.quantity, "error", err)
					*blocks = append(*blocks, extra...)
					// Re-read this block, now holding one tag, in this pass.
					i--
					continue
				}
				// A single tag the device refuses: the device is there and
				// says no, which is bad data rather than no data.
				for _, pt := range b.tags {
					emit(ctx, out, driver.Sample{
						SourceID:    sourceID,
						Address:     pt.tag.Name,
						DataType:    typeNameFor(pt.tag.Type),
						Quality:     driver.Bad,
						SourceTime:  time.Now().UTC(),
						GatewayTime: time.Now().UTC(),
					})
				}
				continue
			}
			return err
		}
	}
	return nil
}

func readBlock(
	ctx context.Context,
	k *conn,
	b *block,
	sourceID string,
	out chan<- driver.Sample,
) error {
	data, err := k.read(b.fc, b.start, b.quantity)
	if err != nil {
		return err
	}

	// One timestamp for every tag in the block: they were read in one
	// request, so they were read at one moment. Stamping each tag as it is
	// decoded would spread one response over a few microseconds of invented
	// event time.
	now := time.Now().UTC()

	if IsBitArea(b.area) {
		for _, pt := range b.tags {
			v, typeName, err := DecodeBit(data, pt.offset)
			if err != nil {
				return fmt.Errorf("tag %s: %w", pt.tag.Name, err)
			}
			emit(ctx, out, driver.Sample{
				SourceID: sourceID, Address: pt.tag.Name, DataType: typeName,
				Value: v, Quality: driver.Good, SourceTime: now, GatewayTime: now,
			})
		}
		return nil
	}

	words, err := Words(data)
	if err != nil {
		return err
	}
	for _, pt := range b.tags {
		if pt.offset+pt.words > len(words) {
			return fmt.Errorf(
				"tag %s needs registers %d..%d of a %d-register response",
				pt.tag.Name, pt.offset, pt.offset+pt.words-1, len(words))
		}
		v, typeName, err := Decode(pt.tag.Type, pt.tag.WordOrder,
			words[pt.offset:pt.offset+pt.words])
		if err != nil {
			return fmt.Errorf("tag %s: %w", pt.tag.Name, err)
		}
		emit(ctx, out, driver.Sample{
			SourceID: sourceID, Address: pt.tag.Name, DataType: typeName,
			Value: v, Quality: driver.Good, SourceTime: now, GatewayTime: now,
		})
	}
	return nil
}

// emit hands a sample downstream, giving up only if the gateway is shutting
// down. The channel is the gateway's buffer; blocking on a full one is
// backpressure, which is the intended behaviour.
func emit(ctx context.Context, out chan<- driver.Sample, s driver.Sample) {
	select {
	case out <- s:
	case <-ctx.Done():
	}
}

// typeNameFor is the platform type name for a Modbus type, used when a tag is
// reported bad and has no value to decode a name from.
func typeNameFor(t contracts.ModbusTagType) string {
	switch t {
	case contracts.ModbusTagTypeBool:
		return "Boolean"
	case contracts.ModbusTagTypeInt16:
		return "Int16"
	case contracts.ModbusTagTypeUint16:
		return "UInt16"
	case contracts.ModbusTagTypeInt32:
		return "Int32"
	case contracts.ModbusTagTypeUint32:
		return "UInt32"
	case contracts.ModbusTagTypeInt64:
		return "Int64"
	case contracts.ModbusTagTypeUint64:
		return "UInt64"
	case contracts.ModbusTagTypeFloat32:
		return "Float"
	case contracts.ModbusTagTypeFloat64:
		return "Double"
	}
	return ""
}

func sleep(ctx context.Context, d time.Duration) bool {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-t.C:
		return true
	}
}

func next(b time.Duration) time.Duration {
	if b *= 2; b > backoffMax {
		return backoffMax
	}
	return b
}

// --- planning ---------------------------------------------------------------

// plannedTag is one tag and where it sits inside its block's response.
type plannedTag struct {
	tag    contracts.ModbusTag
	offset int // bits past the block start for bit areas, registers otherwise
	words  int
}

// block is one read request and the tags it serves.
type block struct {
	area     contracts.ModbusTagArea
	fc       byte
	start    int
	quantity int
	tags     []plannedTag
}

// split narrows a multi-tag block to its first tag and returns a block for
// each of the others, for the caller to add to the plan.
//
// It returns nothing for a block that is already one tag, which is how the
// caller tells "the device refuses this range" from "the device refuses this
// one address".
func (b *block) split() []*block {
	if len(b.tags) <= 1 {
		return nil
	}
	rest := b.tags[1:]
	extra := make([]*block, 0, len(rest))
	for _, pt := range rest {
		extra = append(extra, single(b.area, b.fc, pt.tag, pt.words))
	}
	// b keeps its identity so the plan's other entries are untouched.
	nb := single(b.area, b.fc, b.tags[0].tag, b.tags[0].words)
	b.start, b.quantity, b.tags = nb.start, nb.quantity, nb.tags
	return extra
}

// single is a block holding one tag.
//
// quantity is words for both kinds of area, which is right for both: a bit
// area carries only bool, bool is one register wide, and both halves of that
// are enforced by contracts.ValidateSource. A separate branch setting it to 1
// for bit areas was dead code -- it could not change the number -- and a
// branch that cannot change anything is a branch nothing can test.
func single(area contracts.ModbusTagArea, fc byte, t contracts.ModbusTag, words int) *block {
	return &block{
		area: area, fc: fc, start: t.Address, quantity: words,
		tags: []plannedTag{{tag: t, offset: 0, words: words}},
	}
}

// plan groups the tags into as few read requests as the limits allow.
//
// Tags are grouped per area -- the four address spaces are separate, so a
// request cannot straddle them -- then sorted by address and merged greedily
// while the span fits one request. Gaps inside a span are read and thrown
// away, which costs nothing on the wire and is how a hundred scattered tags
// become a handful of requests. Where a device refuses a span because of an
// unmapped hole in it, pollOnce splits that block and the tags are read one
// at a time instead.
func plan(m *contracts.ModbusTcpSettings) ([]*block, error) {
	byArea := map[contracts.ModbusTagArea][]contracts.ModbusTag{}
	order := []contracts.ModbusTagArea{}
	for _, t := range m.Tags {
		if _, seen := byArea[t.Area]; !seen {
			order = append(order, t.Area)
		}
		byArea[t.Area] = append(byArea[t.Area], t)
	}

	var out []*block
	for _, area := range order {
		tags := byArea[area]
		fc, err := functionFor(area)
		if err != nil {
			return nil, err
		}

		limit := m.MaxRegistersPerRead
		if IsBitArea(area) {
			limit = maxBitsPerRead
		}

		sort.Slice(tags, func(i, j int) bool { return tags[i].Address < tags[j].Address })

		var cur *block
		for _, t := range tags {
			words := contracts.WordsFor(t.Type)
			if words == 0 {
				return nil, fmt.Errorf("tag %s: no register width for type %q", t.Name, t.Type)
			}
			span := words
			if IsBitArea(area) {
				span = 1
			}

			if cur != nil {
				end := t.Address + span
				if end-cur.start <= limit {
					cur.quantity = end - cur.start
					cur.tags = append(cur.tags, plannedTag{
						tag: t, offset: t.Address - cur.start, words: words,
					})
					continue
				}
			}
			cur = &block{
				area: area, fc: fc, start: t.Address, quantity: span,
				tags: []plannedTag{{tag: t, offset: 0, words: words}},
			}
			out = append(out, cur)
		}
	}
	return out, nil
}
