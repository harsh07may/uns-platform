// Package modbus speaks Modbus TCP and presents it as a driver.Driver.
//
// The protocol is hand-written rather than taken from a library, for one
// reason: almost everything that can go wrong with Modbus returns a plausible
// wrong number rather than an error. A response matched to the wrong request,
// a register count off by one, a word order guessed -- each of those produces
// a value that looks like a reading. Owning the framing is what makes those
// cases testable, and every one of them has a test here.
//
// What the protocol does not provide, and the gateway therefore must: there is
// no subscription, so the only thing deciding how current a value is, is the
// poll interval; there is no discovery, so a register map is a document a
// person supplies; there is no type information, so every tag states its own
// type and word order; and there is no authentication or encryption anywhere,
// which is why no gateway setting pretends to soften it.
package modbus

import (
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"sync"
	"time"

	"uns/gateway/internal/contracts"
)

// Function codes. Only the four read codes exist here: the gateway collects
// data and never writes to a device, and a driver that cannot write cannot be
// talked into it.
const (
	fcReadCoils            = 0x01
	fcReadDiscreteInputs   = 0x02
	fcReadHoldingRegisters = 0x03
	fcReadInputRegisters   = 0x04
)

// Protocol limits, from the Modbus application protocol specification. They
// are the largest a single response can carry, not a tuning choice: a request
// beyond them is refused by the device, every time, forever.
const (
	// maxBitsPerRead is the limit for coils and discrete inputs.
	maxBitsPerRead = 2000
	// MaxRegistersPerRead is the limit for holding and input registers. A
	// configuration may ask for less; it may not ask for more, which is why
	// the schema caps max_registers_per_read here too.
	MaxRegistersPerRead = 125

	// mbapLen is the Modbus Application Protocol header: transaction id,
	// protocol id, length, unit id.
	mbapLen = 7
)

// functionFor is the read function code for an address space.
//
// The four spaces are genuinely separate address spaces, not ranges within
// one: address 0 means a different thing in each. Reading a coil address from
// the holding-register space returns whatever happens to live there, which is
// a number, which is why this mapping is total and has no default.
func functionFor(area contracts.ModbusTagArea) (byte, error) {
	switch area {
	case contracts.ModbusTagAreaCoil:
		return fcReadCoils, nil
	case contracts.ModbusTagAreaDiscreteInput:
		return fcReadDiscreteInputs, nil
	case contracts.ModbusTagAreaHoldingRegister:
		return fcReadHoldingRegisters, nil
	case contracts.ModbusTagAreaInputRegister:
		return fcReadInputRegisters, nil
	}
	return 0, fmt.Errorf("modbus: no function code for area %q", area)
}

// IsBitArea reports whether an area is addressed as single bits rather than
// 16-bit words.
func IsBitArea(area contracts.ModbusTagArea) bool {
	return area == contracts.ModbusTagAreaCoil ||
		area == contracts.ModbusTagAreaDiscreteInput
}

// Exception is a Modbus exception response: the device understood the request
// and refused it.
//
// It is kept distinct from a transport error because the two call for opposite
// behaviour. A transport error means the connection is gone and everything
// this device carries is now unknown. An exception means this particular
// request will be refused again -- an unmapped address, a count the device
// will not serve -- so reconnecting changes nothing and only the tags in that
// request are affected.
type Exception struct {
	Function byte
	Code     byte
}

func (e Exception) Error() string {
	return fmt.Sprintf("modbus exception %#02x (%s) for function %#02x",
		e.Code, exceptionText(e.Code), e.Function)
}

func exceptionText(code byte) string {
	switch code {
	case 0x01:
		return "illegal function"
	case 0x02:
		return "illegal data address"
	case 0x03:
		return "illegal data value"
	case 0x04:
		return "device failure"
	case 0x05:
		return "acknowledge"
	case 0x06:
		return "device busy"
	case 0x08:
		return "memory parity error"
	case 0x0A:
		return "gateway path unavailable"
	case 0x0B:
		return "gateway target device failed to respond"
	}
	return "unknown"
}

// conn is one connection to one device. Requests are serialised: Modbus TCP
// permits several outstanding transactions, but plenty of devices answer them
// out of order or drop all but the last, and a response matched to the wrong
// request is a wrong value with no error.
type conn struct {
	mu      sync.Mutex
	c       net.Conn
	unitID  byte
	timeout time.Duration
	tid     uint16
}

// dial opens a connection. The deadline covers the TCP handshake only; each
// request sets its own.
func dial(host string, port int, unitID byte, timeout time.Duration) (*conn, error) {
	addr := net.JoinHostPort(host, fmt.Sprint(port))
	c, err := net.DialTimeout("tcp", addr, timeout)
	if err != nil {
		return nil, fmt.Errorf("modbus: dial %s: %w", addr, err)
	}
	// Modbus requests are tiny and latency is the whole point of the poll
	// interval, so there is nothing to gain by letting the kernel wait for
	// more bytes before sending.
	if tcp, ok := c.(*net.TCPConn); ok {
		_ = tcp.SetNoDelay(true)
	}
	return &conn{c: c, unitID: unitID, timeout: timeout}, nil
}

func (k *conn) Close() error {
	if k == nil || k.c == nil {
		return nil
	}
	return k.c.Close()
}

// read issues one read request and returns the data bytes of the response.
//
// quantity is in the unit the function code addresses: bits for the two bit
// areas, 16-bit registers for the other two.
func (k *conn) read(fc byte, address, quantity int) ([]byte, error) {
	if quantity <= 0 {
		return nil, fmt.Errorf("modbus: refusing to read %d items", quantity)
	}
	limit := MaxRegistersPerRead
	if fc == fcReadCoils || fc == fcReadDiscreteInputs {
		limit = maxBitsPerRead
	}
	if quantity > limit {
		return nil, fmt.Errorf(
			"modbus: %d items in one request exceeds the protocol limit of %d for function %#02x",
			quantity, limit, fc)
	}
	// Address plus quantity must stay inside the 16-bit address space. The
	// device would answer an illegal-data-address exception; refusing here
	// keeps the error specific to the request that is wrong.
	if address < 0 || address+quantity-1 > 0xFFFF {
		return nil, fmt.Errorf(
			"modbus: %d items from address %d runs past the end of the address space",
			quantity, address)
	}

	k.mu.Lock()
	defer k.mu.Unlock()

	k.tid++
	tid := k.tid

	req := make([]byte, mbapLen+5)
	binary.BigEndian.PutUint16(req[0:2], tid)
	binary.BigEndian.PutUint16(req[2:4], 0) // protocol id: always 0 for Modbus
	binary.BigEndian.PutUint16(req[4:6], 6) // unit id + 5 PDU bytes
	req[6] = k.unitID
	req[7] = fc
	binary.BigEndian.PutUint16(req[8:10], uint16(address))
	binary.BigEndian.PutUint16(req[10:12], uint16(quantity))

	deadline := time.Now().Add(k.timeout)
	if err := k.c.SetDeadline(deadline); err != nil {
		return nil, fmt.Errorf("modbus: set deadline: %w", err)
	}
	if _, err := k.c.Write(req); err != nil {
		return nil, fmt.Errorf("modbus: write request: %w", err)
	}

	header := make([]byte, mbapLen)
	if _, err := io.ReadFull(k.c, header); err != nil {
		return nil, fmt.Errorf("modbus: read response header: %w", err)
	}
	gotTID := binary.BigEndian.Uint16(header[0:2])
	if gotTID != tid {
		// A response carrying someone else's transaction id means this
		// connection's requests and responses have come out of step. Taking
		// the body anyway would publish one register's value under another's
		// name, so the connection is finished.
		return nil, fmt.Errorf(
			"modbus: response for transaction %d arrived for request %d; "+
				"the connection is out of step", gotTID, tid)
	}
	if proto := binary.BigEndian.Uint16(header[2:4]); proto != 0 {
		return nil, fmt.Errorf("modbus: response protocol id %d, want 0", proto)
	}
	length := int(binary.BigEndian.Uint16(header[4:6]))
	if length < 2 {
		return nil, fmt.Errorf("modbus: response length field is %d", length)
	}
	// The length field counts the unit id, which the header already holds.
	body := make([]byte, length-1)
	if _, err := io.ReadFull(k.c, body); err != nil {
		return nil, fmt.Errorf("modbus: read response body: %w", err)
	}

	gotFC := body[0]
	if gotFC == fc|0x80 {
		if len(body) < 2 {
			return nil, errors.New("modbus: exception response carries no exception code")
		}
		return nil, Exception{Function: fc, Code: body[1]}
	}
	if gotFC != fc {
		return nil, fmt.Errorf("modbus: response for function %#02x, want %#02x", gotFC, fc)
	}
	if len(body) < 2 {
		return nil, errors.New("modbus: response carries no byte count")
	}
	count := int(body[1])
	data := body[2:]
	if len(data) != count {
		return nil, fmt.Errorf(
			"modbus: response says %d data bytes and carries %d", count, len(data))
	}

	want := expectedBytes(fc, quantity)
	if count != want {
		// Short by one register is the classic off-by-one, and it is silent:
		// the words that did arrive would decode into perfectly plausible
		// numbers for the wrong addresses.
		return nil, fmt.Errorf(
			"modbus: asked for %d items and got %d data bytes, want %d",
			quantity, count, want)
	}
	return data, nil
}

// expectedBytes is how many data bytes a correct response to this request
// carries. Bit areas pack eight bits to a byte and round up.
func expectedBytes(fc byte, quantity int) int {
	if fc == fcReadCoils || fc == fcReadDiscreteInputs {
		return (quantity + 7) / 8
	}
	return quantity * 2
}
