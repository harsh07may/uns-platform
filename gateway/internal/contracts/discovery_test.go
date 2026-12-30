package contracts

import (
	"strings"
	"testing"
)

func opcuaConnRequest() DiscoveryRequest {
	return DiscoveryRequest{
		GatewayId:     "gw_lab_1",
		CorrelationId: "0f8c2a4b6d1e3f50",
		SourceId:      "rig_plc",
		Protocol:      DiscoveryRequestProtocolOpcua,
		Opcua: &OpcuaConnection{
			Endpoint:       "opc.tcp://testserver:4840",
			SecurityPolicy: OpcuaConnectionSecurityPolicyBasic256Sha256,
			SecurityMode:   OpcuaConnectionSecurityModeSignAndEncrypt,
		},
	}
}

func mqttConnRequest(filter string) DiscoveryRequest {
	return DiscoveryRequest{
		GatewayId:     "gw_site_b",
		CorrelationId: "4d9e7b1a2c8f6035",
		SourceId:      "weather_station",
		Protocol:      DiscoveryRequestProtocolMqtt,
		Mqtt: &MqttConnection{
			BrokerUrl:   "mqtts://sensors.site-b.example:8883",
			TopicFilter: &filter,
		},
	}
}

// The rule the file exists for, on the request side. A request whose protocol
// and connection object disagree would be dialled by the wrong driver -- an
// MQTT connection handed to the OPC UA browser is a nil endpoint -- and
// nothing in the schema catches it.
func TestDiscoveryRequestNeedsTheConnectionItsProtocolNames(t *testing.T) {
	t.Run("matching pair is accepted", func(t *testing.T) {
		if err := ValidateDiscoveryRequest(opcuaConnRequest()); err != nil {
			t.Fatalf("a matching opcua pair must be accepted: %v", err)
		}
		if err := ValidateDiscoveryRequest(mqttConnRequest("site-b/#")); err != nil {
			t.Fatalf("a matching mqtt pair must be accepted: %v", err)
		}
	})

	t.Run("no connection object at all", func(t *testing.T) {
		r := opcuaConnRequest()
		r.Opcua = nil
		err := ValidateDiscoveryRequest(r)
		if err == nil {
			t.Fatal("an opcua request with no opcua connection must be refused")
		}
		if !strings.Contains(err.Error(), "no \"opcua\" connection object") {
			t.Errorf("the error must name what is missing, got: %v", err)
		}
	})

	t.Run("the wrong connection object", func(t *testing.T) {
		r := opcuaConnRequest()
		r.Opcua = nil
		r.Mqtt = mqttConnRequest("site-b/#").Mqtt
		err := ValidateDiscoveryRequest(r)
		if err == nil {
			t.Fatal("protocol opcua with an mqtt connection must be refused")
		}
		if !strings.Contains(err.Error(), "must name the same driver") {
			t.Errorf("the error must say the two disagree, got: %v", err)
		}
	})

	t.Run("both connection objects", func(t *testing.T) {
		r := opcuaConnRequest()
		r.Mqtt = mqttConnRequest("site-b/#").Mqtt
		err := ValidateDiscoveryRequest(r)
		if err == nil {
			t.Fatal("two connection objects must be refused")
		}
		if !strings.Contains(err.Error(), "browses one device") {
			t.Errorf("the error must say a request browses one device, got: %v", err)
		}
	})
}

// modbus_tcp is the one protocol with no connection object, because it has no
// discovery. The asymmetry is the contract; a request carrying one was built
// by something that has not read it.
func TestModbusDiscoveryRequestCarriesNoConnection(t *testing.T) {
	bare := DiscoveryRequest{
		GatewayId:     "gw1",
		CorrelationId: "a1b2c3d4e5f60718",
		SourceId:      "press_meter",
		Protocol:      DiscoveryRequestProtocolModbusTcp,
	}
	if err := ValidateDiscoveryRequest(bare); err != nil {
		t.Fatalf("a bare modbus_tcp request is the whole contract: %v", err)
	}

	withOne := bare
	withOne.Opcua = opcuaConnRequest().Opcua
	err := ValidateDiscoveryRequest(withOne)
	if err == nil {
		t.Fatal("modbus_tcp with a connection object must be refused")
	}
	if !strings.Contains(err.Error(), "has no discovery") {
		t.Errorf("the error must say modbus has no discovery, got: %v", err)
	}
}

// A broker is tried before anybody has chosen its topics, but it cannot be
// listened to without one.
func TestOnlyABrowseOfABrokerNeedsATopic(t *testing.T) {
	r := mqttConnRequest("")
	r.Mqtt.TopicFilter = nil
	r.Mode = DiscoveryRequestModeConnect
	if err := ValidateDiscoveryRequest(r); err != nil {
		t.Errorf("a broker can be tried without a topic: %v", err)
	}
	r.Mode = DiscoveryRequestModeBrowse
	if err := ValidateDiscoveryRequest(r); err == nil || !strings.Contains(err.Error(), "which topics") {
		t.Errorf("a browse with no topic: got %v, want to be asked for one", err)
	}
}

// The same reserved-namespace rule as a configured MQTT source. A discovery
// request is a connection somebody typed that has never been through
// configuration validation, so observing `raw/#` on this platform's own broker
// would offer the gateway's own output back as tags to collect.
func TestDiscoveryRequestRefusesAFilterIntoOurOwnNamespaces(t *testing.T) {
	for _, filter := range []string{"#", "raw/#", "raw/+/+", "+/gw1/#", "config/+/desired", "_meta/#"} {
		err := ValidateDiscoveryRequest(mqttConnRequest(filter))
		if err == nil {
			t.Errorf("filter %q reaches this platform's own namespaces and must be refused", filter)
			continue
		}
		if !strings.Contains(err.Error(), "not device discovery") {
			t.Errorf("filter %q: the error must say why, got: %v", filter, err)
		}
	}
	for _, filter := range []string{"site-b/#", "plant/+/temperature", "raw"} {
		if err := ValidateDiscoveryRequest(mqttConnRequest(filter)); err != nil {
			t.Errorf("filter %q is outside our namespaces and must be accepted: %v", filter, err)
		}
	}
}

func okResponse() DiscoveryResponse {
	return DiscoveryResponse{
		GatewayId:     "gw_lab_1",
		CorrelationId: "0f8c2a4b6d1e3f50",
		SourceId:      "rig_plc",
		Protocol:      DiscoveryResponseProtocolOpcua,
		Status:        DiscoveryResponseStatusOk,
		Nodes:         []DiscoveredNode{},
	}
}

// An empty list is a real answer -- a folder with no children, a filter nobody
// published on -- and the shape that says so must be accepted, because it is
// the shape the gateway itself produces.
func TestAnEmptyDiscoveryIsASuccess(t *testing.T) {
	if err := ValidateDiscoveryResponse(okResponse()); err != nil {
		t.Fatalf("ok with no nodes is a folder with no children: %v", err)
	}
}

func TestDiscoveryResponsePairsStatusWithError(t *testing.T) {
	t.Run("ok with an error", func(t *testing.T) {
		r := okResponse()
		r.Error = ptrTo("connect: i/o timeout")
		if err := ValidateDiscoveryResponse(r); err == nil {
			t.Fatal("a successful discovery carrying an error must be refused")
		}
	})

	for _, status := range []DiscoveryResponseStatus{
		DiscoveryResponseStatusRefused, DiscoveryResponseStatusFailed,
	} {
		t.Run(string(status)+" with no error", func(t *testing.T) {
			r := okResponse()
			r.Status = status
			err := ValidateDiscoveryResponse(r)
			if err == nil {
				t.Fatalf("%s with no error leaves a person a blank panel", status)
			}
			if !strings.Contains(err.Error(), "blank panel") {
				t.Errorf("the error must say why, got: %v", err)
			}
		})

		t.Run(string(status)+" with whitespace for an error", func(t *testing.T) {
			r := okResponse()
			r.Status = status
			r.Error = ptrTo("   ")
			if err := ValidateDiscoveryResponse(r); err == nil {
				t.Fatalf("%s with a blank error is still a blank panel", status)
			}
		})

		t.Run(string(status)+" listing nodes", func(t *testing.T) {
			r := okResponse()
			r.Status = status
			r.Error = ptrTo("something went wrong")
			r.Nodes = []DiscoveredNode{{Address: "ns=2;s=A", Name: "A"}}
			err := ValidateDiscoveryResponse(r)
			if err == nil {
				t.Fatalf("%s must not also report findings", status)
			}
			if !strings.Contains(err.Error(), "nothing was discovered") {
				t.Errorf("the error must say nothing was discovered, got: %v", err)
			}
		})
	}
}

func TestUnknownDiscoveryStatusIsRefused(t *testing.T) {
	r := okResponse()
	r.Status = "partial"
	if err := ValidateDiscoveryResponse(r); err == nil {
		t.Fatal("a status this build does not know must be refused, not assumed benign")
	}
}

// Addresses become raw topics once chosen. Two nodes at one address would
// offer a person two entries that collect to the same place, and whichever
// they picked second would look like a correction of the first.
func TestDuplicateDiscoveredAddressesAreRefused(t *testing.T) {
	r := okResponse()
	r.Nodes = []DiscoveredNode{
		{Address: "ns=2;s=A", Name: "A"},
		{Address: "ns=2;s=A", Name: "A again"},
	}
	err := ValidateDiscoveryResponse(r)
	if err == nil {
		t.Fatal("two nodes at one address must be refused")
	}
	if !strings.Contains(err.Error(), "ns=2;s=A") {
		t.Errorf("the error must name the address, got: %v", err)
	}
}

// A sample and its count are one fact in two fields. "Seen 400 times" beside no
// payload, or a payload beside no count, is half a fact, and both halves come
// from the same observation.
func TestASampleAndItsCountTravelTogether(t *testing.T) {
	seen := 4
	t.Run("both", func(t *testing.T) {
		r := okResponse()
		r.Protocol = DiscoveryResponseProtocolMqtt
		r.Nodes = []DiscoveredNode{
			{Address: "plant/a", Name: "plant/a", Sample: ptrTo("18.4"), Seen: &seen},
		}
		if err := ValidateDiscoveryResponse(r); err != nil {
			t.Fatalf("a sample with its count is what observation produces: %v", err)
		}
	})
	t.Run("sample without a count", func(t *testing.T) {
		r := okResponse()
		r.Nodes = []DiscoveredNode{
			{Address: "plant/a", Name: "plant/a", Sample: ptrTo("18.4")},
		}
		if err := ValidateDiscoveryResponse(r); err == nil {
			t.Fatal("a sample with no count must be refused")
		}
	})
	t.Run("count without a sample", func(t *testing.T) {
		r := okResponse()
		r.Nodes = []DiscoveredNode{
			{Address: "plant/a", Name: "plant/a", Seen: &seen},
		}
		if err := ValidateDiscoveryResponse(r); err == nil {
			t.Fatal("a count with no sample must be refused")
		}
	})
	t.Run("neither, which is every browse", func(t *testing.T) {
		r := okResponse()
		r.Nodes = []DiscoveredNode{{Address: "ns=2;s=A", Name: "A"}}
		if err := ValidateDiscoveryResponse(r); err != nil {
			t.Fatalf("a browsed node has neither, and that is the normal case: %v", err)
		}
	})
}

func ptrTo[T any](v T) *T { return &v }
