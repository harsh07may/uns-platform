package modbus

import (
	"encoding/binary"
	"io"
	"net"
	"strconv"
	"sync"
	"testing"
	"time"
)

// fakeDevice is a Modbus TCP server that answers from maps a test controls.
//
// It is deliberately a real socket speaking real frames rather than a stub at
// the conn boundary. Most of what goes wrong with Modbus is framing -- a
// response matched to the wrong request, a byte count that disagrees with the
// data, a device that answers the previous question -- and none of that is
// reachable from a test that replaces the wire.
type fakeDevice struct {
	t  *testing.T
	ln net.Listener

	mu        sync.Mutex
	registers map[int]uint16 // holding and input share one map; tests use one area each
	bits      map[int]bool
	// exceptFor returns a non-zero exception code to answer with, given the
	// request. nil answers normally.
	exceptFor func(fc byte, address, quantity int) byte
	// corrupt rewrites a response frame just before it goes out, so framing
	// faults can be provoked exactly.
	corrupt func(frame []byte) []byte
	// closeAfter closes the connection once this many requests have been
	// served. 0 never closes.
	closeAfter int
	served     int
	// requests records every request the device was asked, for tests about
	// how the plan is read rather than what comes back.
	requests []request
}

type request struct {
	fc       byte
	address  int
	quantity int
}

func newFakeDevice(t *testing.T) *fakeDevice {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen: %v", err)
	}
	d := &fakeDevice{
		t:         t,
		ln:        ln,
		registers: map[int]uint16{},
		bits:      map[int]bool{},
	}
	t.Cleanup(func() { _ = ln.Close() })
	go d.serve()
	return d
}

func (d *fakeDevice) hostPort() (string, int) {
	addr := d.ln.Addr().(*net.TCPAddr)
	return "127.0.0.1", addr.Port
}

func (d *fakeDevice) port() int {
	_, p := d.hostPort()
	return p
}

// setRegisters writes consecutive registers starting at address.
func (d *fakeDevice) setRegisters(address int, words ...uint16) {
	d.mu.Lock()
	defer d.mu.Unlock()
	for i, w := range words {
		d.registers[address+i] = w
	}
}

func (d *fakeDevice) setBit(address int, v bool) {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.bits[address] = v
}

func (d *fakeDevice) snapshotRequests() []request {
	d.mu.Lock()
	defer d.mu.Unlock()
	return append([]request(nil), d.requests...)
}

func (d *fakeDevice) serve() {
	for {
		c, err := d.ln.Accept()
		if err != nil {
			return
		}
		go d.handle(c)
	}
}

func (d *fakeDevice) handle(c net.Conn) {
	defer func() { _ = c.Close() }()
	for {
		header := make([]byte, mbapLen)
		if _, err := io.ReadFull(c, header); err != nil {
			return
		}
		length := int(binary.BigEndian.Uint16(header[4:6]))
		body := make([]byte, length-1)
		if _, err := io.ReadFull(c, body); err != nil {
			return
		}

		tid := binary.BigEndian.Uint16(header[0:2])
		unit := header[6]
		fc := body[0]
		address := int(binary.BigEndian.Uint16(body[1:3]))
		quantity := int(binary.BigEndian.Uint16(body[3:5]))

		d.mu.Lock()
		d.requests = append(d.requests, request{fc: fc, address: address, quantity: quantity})
		d.served++
		served := d.served
		closeAfter := d.closeAfter
		exceptFor := d.exceptFor
		corrupt := d.corrupt
		d.mu.Unlock()

		var pdu []byte
		if exceptFor != nil {
			if code := exceptFor(fc, address, quantity); code != 0 {
				pdu = []byte{fc | 0x80, code}
			}
		}
		if pdu == nil {
			pdu = d.answer(fc, address, quantity)
		}

		frame := make([]byte, 0, mbapLen+len(pdu))
		head := make([]byte, mbapLen)
		binary.BigEndian.PutUint16(head[0:2], tid)
		binary.BigEndian.PutUint16(head[2:4], 0)
		binary.BigEndian.PutUint16(head[4:6], uint16(1+len(pdu)))
		head[6] = unit
		frame = append(frame, head...)
		frame = append(frame, pdu...)

		if corrupt != nil {
			frame = corrupt(frame)
		}
		if _, err := c.Write(frame); err != nil {
			return
		}

		if closeAfter > 0 && served >= closeAfter {
			return
		}
	}
}

func (d *fakeDevice) answer(fc byte, address, quantity int) []byte {
	d.mu.Lock()
	defer d.mu.Unlock()

	switch fc {
	case fcReadCoils, fcReadDiscreteInputs:
		n := (quantity + 7) / 8
		data := make([]byte, n)
		for i := 0; i < quantity; i++ {
			if d.bits[address+i] {
				data[i/8] |= 1 << uint(i%8)
			}
		}
		return append([]byte{fc, byte(n)}, data...)
	case fcReadHoldingRegisters, fcReadInputRegisters:
		data := make([]byte, quantity*2)
		for i := 0; i < quantity; i++ {
			binary.BigEndian.PutUint16(data[i*2:i*2+2], d.registers[address+i])
		}
		return append([]byte{fc, byte(quantity * 2)}, data...)
	}
	return []byte{fc | 0x80, 0x01}
}

// waitFor polls until cond holds, so a test waits only as long as it must.
func waitFor(t *testing.T, timeout time.Duration, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(2 * time.Millisecond)
	}
	t.Fatalf("timed out after %s waiting for %s", timeout, what)
}

func portString(p int) string { return strconv.Itoa(p) }
