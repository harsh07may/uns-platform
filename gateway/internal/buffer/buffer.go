// Package buffer is the gateway's write-ahead queue. Every value change is
// written to disk before it is published, so a broker outage, a network cut or
// a power loss costs nothing: the gateway republishes from here on restart.
//
// It also owns the per-source sequence number. That number is part of the
// historian's dedup key, so it is persisted and continues across restarts: a
// sequence that restarted at 1 would collide with rows already stored, and the
// historian would discard new data as duplicate.
package buffer

import (
	"encoding/binary"
	"errors"
	"fmt"
	"sync"
	"time"

	bolt "go.etcd.io/bbolt"
)

var (
	bucketQueue = []byte("q")
	bucketSeq   = []byte("seq")
	bucketMeta  = []byte("meta")

	keyBytes    = []byte("bytes")
	keyDropped  = []byte("dropped")
	keySetAside = []byte("set_aside")
	keyAckedAt  = []byte("acked_at")
	keyNextKey  = []byte("next_key")
)

// Item is a value change waiting to be numbered and encoded. Encode is called
// inside the append transaction with the sequence number the item is given, so
// the number that reaches the payload is the one that was persisted.
type Item struct {
	SourceID string
	Topic    string
	Enqueued time.Time
	Encode   func(seq uint64) ([]byte, error)
}

// Message is a queued message ready to publish. Enqueued is the sample's
// gateway time, stored with the message so publish latency stays measurable
// after a restart.
type Message struct {
	Key      uint64
	Topic    string
	Payload  []byte
	Enqueued time.Time
}

type Stats struct {
	Depth   int
	Bytes   int64
	Dropped uint64
	// SetAside is how many messages were given up on. See Buffer.SetAside.
	SetAside uint64
	// AckedAt is when a message was last acknowledged, or zero.
	AckedAt time.Time
}

type Buffer struct {
	db       *bolt.DB
	maxBytes int64

	mu       sync.Mutex
	depth    int
	bytes    int64
	dropped  uint64
	setAside uint64
	ackedAt  time.Time
	nextKey  uint64
}

// Open opens or creates the buffer at path. maxBytes caps the queue: when it
// is exceeded the oldest messages are dropped and counted, because in a long
// outage the newest data is what an operator is looking at, and a queue that
// grew without limit would take the gateway's disk with it.
//
// Writes are synced, so an Append that returns has survived a power loss.
func Open(path string, maxBytes int64) (*Buffer, error) {
	if maxBytes <= 0 {
		return nil, fmt.Errorf("maxBytes must be positive, got %d", maxBytes)
	}
	db, err := bolt.Open(path, 0o600, &bolt.Options{
		Timeout: 5 * time.Second,
		NoSync:  false,
	})
	if err != nil {
		return nil, fmt.Errorf("open buffer %s: %w", path, err)
	}

	b := &Buffer{db: db, maxBytes: maxBytes}
	if err := db.Update(func(tx *bolt.Tx) error {
		for _, name := range [][]byte{bucketQueue, bucketSeq, bucketMeta} {
			if _, err := tx.CreateBucketIfNotExists(name); err != nil {
				return fmt.Errorf("create bucket %s: %w", name, err)
			}
		}
		meta := tx.Bucket(bucketMeta)
		b.bytes = int64(readUint64(meta, keyBytes))
		b.dropped = readUint64(meta, keyDropped)
		b.setAside = readUint64(meta, keySetAside)
		if at := readUint64(meta, keyAckedAt); at > 0 {
			b.ackedAt = time.Unix(0, int64(at))
		}
		b.nextKey = readUint64(meta, keyNextKey)
		if b.nextKey == 0 {
			b.nextKey = 1
		}
		b.depth = tx.Bucket(bucketQueue).Stats().KeyN
		return nil
	}); err != nil {
		db.Close()
		return nil, err
	}
	return b, nil
}

func (b *Buffer) Close() error {
	return b.db.Close()
}

// Append numbers, encodes and stores a batch in one transaction, then drops
// the oldest messages while the queue is over its cap.
//
// The whole batch commits or none of it does. In particular an encoder that
// fails consumes no sequence number: a gap in the dedup key would be
// indistinguishable to the historian from a message it had already seen.
func (b *Buffer) Append(items []Item) error {
	if len(items) == 0 {
		return nil
	}

	b.mu.Lock()
	defer b.mu.Unlock()

	var (
		newDepth   = b.depth
		newBytes   = b.bytes
		newDropped = b.dropped
		newNextKey = b.nextKey
	)

	err := b.db.Update(func(tx *bolt.Tx) error {
		queue := tx.Bucket(bucketQueue)
		seqs := tx.Bucket(bucketSeq)
		meta := tx.Bucket(bucketMeta)

		// Sequence numbers within this batch are tracked here so that several
		// items for one source in a single call number consecutively.
		pending := make(map[string]uint64, len(items))

		for i := range items {
			it := &items[i]
			if it.SourceID == "" {
				return fmt.Errorf("item %d has no source id", i)
			}
			if it.Encode == nil {
				return fmt.Errorf("item %d has no encoder", i)
			}

			source := []byte(it.SourceID)
			current, ok := pending[it.SourceID]
			if !ok {
				current = readUint64(seqs, source)
			}
			next := current + 1
			pending[it.SourceID] = next

			payload, err := it.Encode(next)
			if err != nil {
				return fmt.Errorf("encode %s seq %d: %w", it.Topic, next, err)
			}

			value := encodeRecord(it.Enqueued, it.Topic, payload)
			key := newNextKey
			newNextKey++
			if err := queue.Put(beUint64(key), value); err != nil {
				return fmt.Errorf("store %s: %w", it.Topic, err)
			}
			newDepth++
			newBytes += int64(len(value))
		}

		for source, seq := range pending {
			if err := seqs.Put([]byte(source), beUint64(seq)); err != nil {
				return fmt.Errorf("store seq for %s: %w", source, err)
			}
		}

		// Trim to the cap from the oldest end. Sequence numbers are untouched:
		// dropping a message must not rewind numbering.
		c := queue.Cursor()
		for newBytes > b.maxBytes {
			k, v := c.First()
			if k == nil {
				break
			}
			size := int64(len(v))
			if err := c.Delete(); err != nil {
				return fmt.Errorf("drop oldest: %w", err)
			}
			newBytes -= size
			newDepth--
			newDropped++
		}

		if err := writeUint64(meta, keyBytes, uint64(newBytes)); err != nil {
			return err
		}
		if err := writeUint64(meta, keyDropped, newDropped); err != nil {
			return err
		}
		return writeUint64(meta, keyNextKey, newNextKey)
	})
	if err != nil {
		return err
	}

	b.depth, b.bytes, b.dropped, b.nextKey = newDepth, newBytes, newDropped, newNextKey
	return nil
}

// Peek returns up to n messages with a key greater than after, in key order.
// The publisher resumes from the last key it saw, so a reconnect does not
// republish what the broker already acknowledged.
func (b *Buffer) Peek(after uint64, n int) ([]Message, error) {
	if n <= 0 {
		return nil, nil
	}
	out := make([]Message, 0, n)
	err := b.db.View(func(tx *bolt.Tx) error {
		c := tx.Bucket(bucketQueue).Cursor()
		for k, v := c.Seek(beUint64(after + 1)); k != nil && len(out) < n; k, v = c.Next() {
			enqueued, topic, payload, err := decodeRecord(v)
			if err != nil {
				return fmt.Errorf("message %d: %w", binary.BigEndian.Uint64(k), err)
			}
			out = append(out, Message{
				Key:      binary.BigEndian.Uint64(k),
				Topic:    topic,
				Payload:  payload,
				Enqueued: enqueued,
			})
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

// Ack removes messages the broker has acknowledged.
func (b *Buffer) Ack(keys []uint64) error { return b.remove(keys, false) }

// SetAside removes messages that can never be delivered, and counts them.
func (b *Buffer) SetAside(keys []uint64) error { return b.remove(keys, true) }

func (b *Buffer) remove(keys []uint64, setAside bool) error {
	if len(keys) == 0 {
		return nil
	}

	b.mu.Lock()
	defer b.mu.Unlock()

	newDepth, newBytes, newSetAside, newAckedAt := b.depth, b.bytes, b.setAside, b.ackedAt
	if !setAside {
		newAckedAt = time.Now()
	}
	err := b.db.Update(func(tx *bolt.Tx) error {
		queue := tx.Bucket(bucketQueue)
		for _, key := range keys {
			k := beUint64(key)
			v := queue.Get(k)
			if v == nil {
				continue // already gone: acking twice is not an error
			}
			size := int64(len(v))
			if err := queue.Delete(k); err != nil {
				return fmt.Errorf("delete %d: %w", key, err)
			}
			newBytes -= size
			newDepth--
			if setAside {
				newSetAside++
			}
		}
		meta := tx.Bucket(bucketMeta)
		if err := writeUint64(meta, keySetAside, newSetAside); err != nil {
			return err
		}
		if !newAckedAt.IsZero() {
			if err := writeUint64(meta, keyAckedAt, uint64(newAckedAt.UnixNano())); err != nil {
				return err
			}
		}
		return writeUint64(meta, keyBytes, uint64(newBytes))
	})
	if err != nil {
		return err
	}

	b.depth, b.bytes, b.setAside, b.ackedAt = newDepth, newBytes, newSetAside, newAckedAt
	return nil
}

func (b *Buffer) Stats() Stats {
	b.mu.Lock()
	defer b.mu.Unlock()
	return Stats{Depth: b.depth, Bytes: b.bytes, Dropped: b.dropped, SetAside: b.setAside, AckedAt: b.ackedAt}
}

// --- record encoding -------------------------------------------------------

// encodeRecord lays out a stored message: the gateway time as Unix nanoseconds,
// then the topic length as a uvarint, then the topic, then the payload.
func encodeRecord(enqueued time.Time, topic string, payload []byte) []byte {
	buf := make([]byte, 0, 8+binary.MaxVarintLen64+len(topic)+len(payload))
	buf = binary.BigEndian.AppendUint64(buf, uint64(enqueued.UnixNano()))
	buf = binary.AppendUvarint(buf, uint64(len(topic)))
	buf = append(buf, topic...)
	buf = append(buf, payload...)
	return buf
}

func decodeRecord(v []byte) (time.Time, string, []byte, error) {
	if len(v) < 8 {
		return time.Time{}, "", nil, errors.New("record is shorter than its timestamp")
	}
	enqueued := time.Unix(0, int64(binary.BigEndian.Uint64(v[:8]))).UTC()

	topicLen, read := binary.Uvarint(v[8:])
	if read <= 0 {
		return time.Time{}, "", nil, errors.New("record has no topic length")
	}
	start := 8 + read
	end := start + int(topicLen)
	if end > len(v) {
		return time.Time{}, "", nil, fmt.Errorf("topic length %d runs past the record", topicLen)
	}
	topic := string(v[start:end])

	// Copy the payload: bbolt's bytes are only valid for the life of the
	// transaction, and the caller publishes after it has closed.
	payload := make([]byte, len(v)-end)
	copy(payload, v[end:])
	return enqueued, topic, payload, nil
}

// --- small helpers ---------------------------------------------------------

func beUint64(v uint64) []byte {
	return binary.BigEndian.AppendUint64(make([]byte, 0, 8), v)
}

func readUint64(bucket *bolt.Bucket, key []byte) uint64 {
	v := bucket.Get(key)
	if len(v) != 8 {
		return 0
	}
	return binary.BigEndian.Uint64(v)
}

func writeUint64(bucket *bolt.Bucket, key []byte, v uint64) error {
	if err := bucket.Put(key, beUint64(v)); err != nil {
		return fmt.Errorf("store %s: %w", key, err)
	}
	return nil
}
