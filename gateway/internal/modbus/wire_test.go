package modbus

import (
	"encoding/binary"
	"errors"
	"strings"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
)

func dialFake(t *testing.T, d *fakeDevice) *conn {
	t.Helper()
	host, port := d.hostPort()
	k, err := dial(host, port, 1, 500*time.Millisecond)
	if err != nil {
		t.Fatalf("dial %s:%s: %v", host, portString(port), err)
	}
	t.Cleanup(func() { _ = k.Close() })
	return k
}

func TestAReadReturnsTheRegistersAsked(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(100, 0x1111, 0x2222, 0x3333)
	k := dialFake(t, d)

	data, err := k.read(fcReadHoldingRegisters, 100, 3)
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	words, err := Words(data)
	if err != nil {
		t.Fatal(err)
	}
	if len(words) != 3 || words[0] != 0x1111 || words[2] != 0x3333 {
		t.Errorf("read %#04x, want [0x1111 0x2222 0x3333]", words)
	}
}

// Each of the four areas is a separate address space, so the function code a
// request carries is the only thing that says which one is being read. A
// request going to the wrong space returns whatever lives at that address
// there -- a number, not an error.
func TestEachAreaUsesItsOwnFunctionCode(t *testing.T) {
	for _, tc := range []struct {
		area contracts.ModbusTagArea
		want byte
	}{
		{contracts.ModbusTagAreaCoil, 0x01},
		{contracts.ModbusTagAreaDiscreteInput, 0x02},
		{contracts.ModbusTagAreaHoldingRegister, 0x03},
		{contracts.ModbusTagAreaInputRegister, 0x04},
	} {
		got, err := functionFor(tc.area)
		if err != nil {
			t.Fatalf("%s: %v", tc.area, err)
		}
		if got != tc.want {
			t.Errorf("%s uses function %#02x, want %#02x", tc.area, got, tc.want)
		}
	}
	if _, err := functionFor(contracts.ModbusTagArea("register")); err == nil {
		t.Error("an area with no function code must be an error, not a default")
	}

	// And the two bit areas are the two the protocol packs as bits.
	for area, want := range map[contracts.ModbusTagArea]bool{
		contracts.ModbusTagAreaCoil:            true,
		contracts.ModbusTagAreaDiscreteInput:   true,
		contracts.ModbusTagAreaHoldingRegister: false,
		contracts.ModbusTagAreaInputRegister:   false,
	} {
		if IsBitArea(area) != want {
			t.Errorf("IsBitArea(%s) = %v, want %v", area, IsBitArea(area), want)
		}
	}
}

// A response carrying another request's transaction id means this
// connection's requests and answers have come out of step. Taking the body
// anyway publishes one register's value under another's name, which is the
// quietest way this protocol can be wrong.
func TestAResponseForAnotherRequestIsRefused(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 0xBEEF)
	d.corrupt = func(frame []byte) []byte {
		out := append([]byte(nil), frame...)
		binary.BigEndian.PutUint16(out[0:2], binary.BigEndian.Uint16(out[0:2])+1)
		return out
	}
	k := dialFake(t, d)

	_, err := k.read(fcReadHoldingRegisters, 0, 1)
	if err == nil {
		t.Fatal("a response for another transaction must not be used")
	}
	if !strings.Contains(err.Error(), "out of step") {
		t.Errorf("the error should say the connection is out of step, got: %v", err)
	}
}

// A byte count that disagrees with the quantity asked for is the classic
// off-by-one, and it is silent: the registers that did arrive decode into
// perfectly plausible numbers for the wrong addresses.
func TestAShortResponseIsRefusedRatherThanDecoded(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 0x0001, 0x0002, 0x0003)
	// Drop the last register and correct both the length field and the byte
	// count, so the frame is internally consistent and only disagrees with
	// the request.
	d.corrupt = func(frame []byte) []byte {
		out := append([]byte(nil), frame[:len(frame)-2]...)
		binary.BigEndian.PutUint16(out[4:6], uint16(len(out)-6))
		out[8] = out[8] - 2
		return out
	}
	k := dialFake(t, d)

	_, err := k.read(fcReadHoldingRegisters, 0, 3)
	if err == nil {
		t.Fatal("a response two bytes short of the request must be refused")
	}
	if !strings.Contains(err.Error(), "want 6") {
		t.Errorf("the error should say how many bytes were expected, got: %v", err)
	}
}

// A device answering a different function has answered a different question.
func TestAResponseForAnotherFunctionIsRefused(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 1)
	d.corrupt = func(frame []byte) []byte {
		out := append([]byte(nil), frame...)
		out[7] = fcReadInputRegisters
		return out
	}
	k := dialFake(t, d)

	if _, err := k.read(fcReadHoldingRegisters, 0, 1); err == nil {
		t.Fatal("a response for function 0x04 must not answer a request for 0x03")
	}
}

// An exception is the device understanding the request and refusing it, which
// is a different thing from the connection being gone: reconnecting cannot
// help, and only the tags in this request are affected.
func TestAnExceptionIsItsOwnKindOfError(t *testing.T) {
	d := newFakeDevice(t)
	d.exceptFor = func(byte, int, int) byte { return 0x02 }
	k := dialFake(t, d)

	_, err := k.read(fcReadHoldingRegisters, 0, 1)
	if err == nil {
		t.Fatal("an exception response must be an error")
	}
	var exc Exception
	if !errors.As(err, &exc) {
		t.Fatalf("the error must be an Exception, got %T: %v", err, err)
	}
	if exc.Code != 0x02 {
		t.Errorf("exception code = %#02x, want 0x02", exc.Code)
	}
	if !strings.Contains(err.Error(), "illegal data address") {
		t.Errorf("the error should name the exception, got: %v", err)
	}
}

// The protocol's own limits. A request beyond them is refused by the device
// every time, so making it is a waste of a poll interval, forever.
func TestRequestsBeyondTheProtocolLimitsAreNotSent(t *testing.T) {
	d := newFakeDevice(t)
	k := dialFake(t, d)

	if _, err := k.read(fcReadHoldingRegisters, 0, MaxRegistersPerRead+1); err == nil {
		t.Errorf("a request for %d registers must be refused", MaxRegistersPerRead+1)
	}
	if _, err := k.read(fcReadHoldingRegisters, 0, MaxRegistersPerRead); err != nil {
		t.Errorf("a request for exactly %d registers is legal: %v", MaxRegistersPerRead, err)
	}
	if _, err := k.read(fcReadCoils, 0, maxBitsPerRead+1); err == nil {
		t.Errorf("a request for %d bits must be refused", maxBitsPerRead+1)
	}
	if _, err := k.read(fcReadCoils, 0, maxBitsPerRead); err != nil {
		t.Errorf("a request for exactly %d bits is legal: %v", maxBitsPerRead, err)
	}
	if _, err := k.read(fcReadHoldingRegisters, 0, 0); err == nil {
		t.Error("a request for no registers must be refused")
	}
	// Bits and registers have different limits, and using the register limit
	// for a bit read would refuse 1875 perfectly legal bits.
	if n := expectedBytes(fcReadCoils, 17); n != 3 {
		t.Errorf("17 bits is %d bytes, want 3", n)
	}
	if n := expectedBytes(fcReadHoldingRegisters, 17); n != 34 {
		t.Errorf("17 registers is %d bytes, want 34", n)
	}
}

// A read that would run past the end of the 16-bit address space is refused
// before it goes out, so the error names the request rather than arriving as a
// generic illegal-data-address from the device.
func TestAReadPastTheAddressSpaceIsRefused(t *testing.T) {
	d := newFakeDevice(t)
	k := dialFake(t, d)

	if _, err := k.read(fcReadHoldingRegisters, 65535, 2); err == nil {
		t.Error("two registers from 65535 must be refused")
	}
	if _, err := k.read(fcReadHoldingRegisters, 65535, 1); err != nil {
		t.Errorf("one register at 65535 is legal: %v", err)
	}
}

// A device that stops answering must time out rather than wait forever: the
// poll interval is the only thing deciding how current a value is, and a read
// with no deadline stops it dead.
func TestAReadTimesOutWhenTheDeviceGoesQuiet(t *testing.T) {
	d := newFakeDevice(t)
	// Answer nothing at all.
	d.corrupt = func([]byte) []byte { return nil }
	host, port := d.hostPort()
	k, err := dial(host, port, 1, 80*time.Millisecond)
	if err != nil {
		t.Fatalf("dial: %v", err)
	}
	defer func() { _ = k.Close() }()

	start := time.Now()
	if _, err := k.read(fcReadHoldingRegisters, 0, 1); err == nil {
		t.Fatal("a device that answers nothing must produce an error")
	}
	if elapsed := time.Since(start); elapsed > 2*time.Second {
		t.Errorf("the read took %s; the timeout is not being applied", elapsed)
	}
}
