package modbus

import (
	"net"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
)

func TestCheckConnectsAndAsksNothing(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	sent := make(chan int, 1)
	go func() {
		c, err := l.Accept()
		if err != nil {
			return
		}
		defer c.Close()
		_ = c.SetReadDeadline(time.Now().Add(2 * time.Second))
		n, _ := c.Read(make([]byte, 16))
		sent <- n
	}()

	req := contracts.DiscoveryRequest{SourceId: "test", ModbusTcp: &contracts.ModbusTcpConnection{
		Host: "127.0.0.1", Port: l.Addr().(*net.TCPAddr).Port}}
	if err := (Driver{}).Check(t.Context(), req); err != nil {
		t.Fatalf("something listens there: %v", err)
	}
	if n := <-sent; n != 0 {
		t.Errorf("%d bytes were sent to a machine that was only to be found", n)
	}

	l.Close()
	if err := (Driver{}).Check(t.Context(), req); err == nil {
		t.Error("nothing listens there any more, and the test passed")
	}
}
