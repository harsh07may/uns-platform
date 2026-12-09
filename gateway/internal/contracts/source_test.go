package contracts

import (
	"encoding/json"
	"strings"
	"testing"
)

func ptr[T any](v T) *T { return &v }

func opcuaSource() Source {
	return Source{
		SourceId: "plc1",
		Protocol: SourceProtocolOpcua,
		Opcua: &OpcuaSettings{
			Endpoint:       "opc.tcp://testserver:4840",
			SecurityPolicy: OpcuaSettingsSecurityPolicyNone,
			SecurityMode:   OpcuaSettingsSecurityModeNone,
			Tags:           []string{"ns=2;s=Temp"},
		},
	}
}

func modbusSource() Source {
	return Source{
		SourceId: "press1",
		Protocol: SourceProtocolModbusTcp,
		ModbusTcp: &ModbusTcpSettings{
			Host: "10.0.0.5",
			Tags: []ModbusTag{{
				Name:      "tonnage",
				Area:      ModbusTagAreaHoldingRegister,
				Address:   0,
				Type:      ModbusTagTypeInt32,
				WordOrder: ModbusTagWordOrderBig,
			}},
		},
	}
}

// --- exactly one settings block, matching the discriminator ----------------

// The rule the schema cannot express, because expressing it with oneOf would
// make go-jsonschema drop every branch.
func TestTwoSettingsBlocksAreRefused(t *testing.T) {
	s := opcuaSource()
	s.ModbusTcp = modbusSource().ModbusTcp

	err := ValidateSource(s)
	if err == nil {
		t.Fatal("a source carrying both opcua and modbus_tcp settings was accepted")
	}
	for _, want := range []string{"opcua", "modbus_tcp"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("the error does not name %s: %v", want, err)
		}
	}
}

func TestASettingsBlockThatDoesNotMatchTheProtocolIsRefused(t *testing.T) {
	s := modbusSource()
	s.Protocol = SourceProtocolOpcua // says opcua, carries modbus_tcp

	err := ValidateSource(s)
	if err == nil {
		t.Fatal("protocol opcua with a modbus_tcp settings block was accepted")
	}
	if !strings.Contains(err.Error(), "opcua") || !strings.Contains(err.Error(), "modbus_tcp") {
		t.Errorf("the error does not name both sides of the mismatch: %v", err)
	}
}

func TestNoSettingsBlockAtAllIsRefused(t *testing.T) {
	s := Source{SourceId: "plc1", Protocol: SourceProtocolOpcua}
	if err := ValidateSource(s); err == nil {
		t.Fatal("a source with no settings object was accepted; it would come " +
			"up with nothing to collect and no complaint")
	}
}

func TestAMatchingPairIsAccepted(t *testing.T) {
	for _, s := range []Source{opcuaSource(), modbusSource()} {
		if err := ValidateSource(s); err != nil {
			t.Errorf("%s: a correct source was refused: %v", s.Protocol, err)
		}
	}
}

// --- the generator defect, as a regression test ----------------------------

// Promoted from the trial that found the defect, and the reason the schema is
// shaped the way it is. A Modbus source must survive a round trip through the
// generated types with every field intact. When the same union was expressed
// with oneOf, it did not: the document validated, and came back stripped of
// everything the branch carried.
func TestAModbusSourceRoundTripsThroughTheGeneratedTypesIntact(t *testing.T) {
	const doc = `{
	  "source_id": "press1",
	  "protocol": "modbus_tcp",
	  "modbus_tcp": {
	    "host": "10.0.0.5",
	    "port": 5020,
	    "unit_id": 3,
	    "poll_interval_ms": 250,
	    "timeout_ms": 750,
	    "max_registers_per_read": 60,
	    "tags": [
	      {"name": "tonnage", "area": "holding_register", "address": 40,
	       "type": "int32", "word_order": "little"}
	    ]
	  }
	}`

	var s Source
	if err := json.Unmarshal([]byte(doc), &s); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if s.ModbusTcp == nil {
		t.Fatal("the modbus_tcp settings object was dropped entirely — this is " +
			"the oneOf defect: the document validates and the fields vanish")
	}

	m := s.ModbusTcp
	for _, c := range []struct {
		field string
		got   any
		want  any
	}{
		{"host", m.Host, "10.0.0.5"},
		{"port", m.Port, 5020},
		{"unit_id", m.UnitId, 3},
		{"poll_interval_ms", m.PollIntervalMs, 250},
		{"timeout_ms", m.TimeoutMs, 750},
		{"max_registers_per_read", m.MaxRegistersPerRead, 60},
		{"tags length", len(m.Tags), 1},
	} {
		if c.got != c.want {
			t.Errorf("%s = %v, want %v", c.field, c.got, c.want)
		}
	}

	tag := m.Tags[0]
	for _, c := range []struct {
		field string
		got   any
		want  any
	}{
		{"name", tag.Name, "tonnage"},
		{"area", string(tag.Area), "holding_register"},
		{"address", tag.Address, 40},
		{"type", string(tag.Type), "int32"},
		{"word_order", string(tag.WordOrder), "little"},
	} {
		if c.got != c.want {
			t.Errorf("tag %s = %v, want %v", c.field, c.got, c.want)
		}
	}

	// And back out again, so the gateway's reported configuration carries what
	// it was given.
	back, err := json.Marshal(s)
	if err != nil {
		t.Fatalf("encode: %v", err)
	}
	if err := ValidateBytes("gateway-config", []byte(`{"revision":1,"gateway_id":"gw1","sources":[`+string(back)+`]}`)); err != nil {
		t.Errorf("the re-encoded source no longer matches the schema: %v", err)
	}
}

// Every Modbus default in the schema is a value whose Go zero would be
// broken, and go-jsonschema's generated UnmarshalJSON is the only thing that
// applies them. A struct built in code rather than decoded gets the zeroes, so
// a driver must take its settings from a decoded configuration -- which is the
// only way they arrive.
func TestSchemaDefaultsStandInForGoZeroValues(t *testing.T) {
	var tag ModbusTag
	if err := json.Unmarshal(
		[]byte(`{"name":"t","area":"holding_register","address":0,"type":"int32"}`),
		&tag); err != nil {
		t.Fatalf("decode tag: %v", err)
	}
	// Word order is undetectable on the wire, so the default has to be the
	// convention most devices follow. Zero is not one of the two values.
	if tag.WordOrder != ModbusTagWordOrderBig {
		t.Errorf("word_order = %q, want big; a zero word order decodes nothing", tag.WordOrder)
	}

	var m ModbusTcpSettings
	if err := json.Unmarshal([]byte(`{"host":"10.0.0.5","tags":[
		{"name":"t","area":"coil","address":0,"type":"bool"}]}`), &m); err != nil {
		t.Fatalf("decode settings: %v", err)
	}
	for _, c := range []struct {
		field string
		got   int
		want  int
		zero  string
	}{
		{"port", m.Port, 502, "port 0 connects to nothing"},
		{"unit_id", m.UnitId, 1, "unit 0 is the broadcast address, which answers nothing"},
		{"poll_interval_ms", m.PollIntervalMs, 1000, "a zero interval polls a device flat out"},
		{"timeout_ms", m.TimeoutMs, 1000, "a zero timeout gives up before the device can answer"},
		{"max_registers_per_read", m.MaxRegistersPerRead, 125, "a zero block size asks for no registers"},
	} {
		if c.got != c.want {
			t.Errorf("%s = %d, want %d: %s", c.field, c.got, c.want, c.zero)
		}
	}
}

// --- MQTT filters that reach this platform's own namespaces ----------------

func mqttType(t MqttSettingsType) *MqttSettingsType { return &t }

func mqttSource(filter string) Source {
	return Source{
		SourceId: "foreign",
		Protocol: SourceProtocolMqtt,
		Mqtt: &MqttSettings{
			Broker:      "mqtt://other-broker:1883",
			TopicFilter: filter,
			Payload:     MqttSettingsPayloadJsonValue,
			// A JSON payload needs a declared type: it is what a message is
			// checked against, and there is no default because a defaulted
			// one would decide what a foreign broker's messages are.
			Type: mqttType(MqttSettingsTypeDouble),
		},
	}
}

// The loop: a gateway subscribing to raw/ republishes into raw/, including its
// own output, which it then collects again.
func TestAFilterThatCanReachAReservedNamespaceIsRefused(t *testing.T) {
	for _, filter := range []string{
		"#",
		"raw/#",
		"raw/+/+/+",
		"raw/gw1/plc1/x",
		"+/#",
		"+/+/+",
		"_meta/#",
		"_meta/+/health",
		"config/+/desired",
		"config/#",
	} {
		t.Run(filter, func(t *testing.T) {
			if err := ValidateSource(mqttSource(filter)); err == nil {
				t.Errorf("filter %q was accepted; it can match this platform's own traffic", filter)
			}
		})
	}
}

// The other half. Without it the rule is satisfied by refusing everything,
// which would make the MQTT driver useless rather than safe.
func TestAnOrdinaryForeignFilterIsAccepted(t *testing.T) {
	for _, filter := range []string{
		"factory/#",
		"plant/+/temperature",
		"sensors/outdoor/temp",
		"raw",       // the single topic "raw", not under the raw/ tree
		"rawdata/#", // a prefix that merely starts with the same letters
		"+",         // one level only, so it cannot reach raw/<anything>
	} {
		t.Run(filter, func(t *testing.T) {
			if err := ValidateSource(mqttSource(filter)); err != nil {
				t.Errorf("filter %q was refused: %v", filter, err)
			}
		})
	}
}

func TestJsonPointerPayloadNeedsItsPointer(t *testing.T) {
	s := mqttSource("factory/#")
	s.Mqtt.Payload = MqttSettingsPayloadJsonPointer
	if err := ValidateSource(s); err == nil {
		t.Error("payload json_pointer with no pointer was accepted")
	}

	s.Mqtt.Pointer = ptr("/temperature")
	if err := ValidateSource(s); err != nil {
		t.Errorf("payload json_pointer with a pointer was refused: %v", err)
	}

	// And a pointer with a payload mode that does not use one is a
	// misunderstanding worth reporting rather than ignoring.
	s.Mqtt.Payload = MqttSettingsPayloadRawString
	if err := ValidateSource(s); err == nil {
		t.Error("a pointer alongside payload raw_string was accepted")
	}
}

// `type` has no default on purpose: a defaulted Double would decide what a
// foreign broker's messages are, then publish every string payload as a null
// with quality bad and call the configuration valid.
func TestAJsonPayloadNeedsADeclaredTypeAndRawStringRefusesOne(t *testing.T) {
	for _, payload := range []MqttSettingsPayload{
		MqttSettingsPayloadJsonValue,
		MqttSettingsPayloadJsonPointer,
	} {
		t.Run(string(payload), func(t *testing.T) {
			s := mqttSource("factory/#")
			s.Mqtt.Payload = payload
			if payload == MqttSettingsPayloadJsonPointer {
				s.Mqtt.Pointer = ptr("/value")
			}

			s.Mqtt.Type = nil
			if err := ValidateSource(s); err == nil {
				t.Error("accepted with no declared type; there is nothing to check a message against")
			}
			for _, typ := range []MqttSettingsType{
				MqttSettingsTypeBoolean,
				MqttSettingsTypeInt64,
				MqttSettingsTypeDouble,
				MqttSettingsTypeString,
			} {
				s.Mqtt.Type = mqttType(typ)
				if err := ValidateSource(s); err != nil {
					t.Errorf("type %s was refused: %v", typ, err)
				}
			}
		})
	}

	// raw_string takes the body as a string and has no JSON type to convert
	// from, so a type other than String is a configuration that cannot mean
	// what it says.
	s := mqttSource("factory/#")
	s.Mqtt.Payload = MqttSettingsPayloadRawString
	s.Mqtt.Type = nil
	if err := ValidateSource(s); err != nil {
		t.Errorf("raw_string with no type was refused: %v", err)
	}
	s.Mqtt.Type = mqttType(MqttSettingsTypeString)
	if err := ValidateSource(s); err != nil {
		t.Errorf("raw_string with type String was refused: %v", err)
	}
	for _, typ := range []MqttSettingsType{
		MqttSettingsTypeBoolean,
		MqttSettingsTypeInt64,
		MqttSettingsTypeDouble,
	} {
		s.Mqtt.Type = mqttType(typ)
		if err := ValidateSource(s); err == nil {
			t.Errorf("raw_string with type %s was accepted", typ)
		}
	}
}

// --- Modbus shape ----------------------------------------------------------

func TestBitAreasCarryOnlyBoolAndRegisterAreasNeverDo(t *testing.T) {
	for _, tc := range []struct {
		area    ModbusTagArea
		typ     ModbusTagType
		wantErr bool
	}{
		{ModbusTagAreaCoil, ModbusTagTypeBool, false},
		{ModbusTagAreaDiscreteInput, ModbusTagTypeBool, false},
		{ModbusTagAreaHoldingRegister, ModbusTagTypeInt32, false},
		{ModbusTagAreaInputRegister, ModbusTagTypeFloat32, false},
		// A coil is one bit. Asking for an int32 from it is not a thing the
		// protocol can do, and the device would answer something unrelated.
		{ModbusTagAreaCoil, ModbusTagTypeInt32, true},
		{ModbusTagAreaDiscreteInput, ModbusTagTypeUint16, true},
		// And a register is 16 bits; bool has no meaning there.
		{ModbusTagAreaHoldingRegister, ModbusTagTypeBool, true},
		{ModbusTagAreaInputRegister, ModbusTagTypeBool, true},
	} {
		t.Run(string(tc.area)+"/"+string(tc.typ), func(t *testing.T) {
			s := modbusSource()
			s.ModbusTcp.Tags[0].Area = tc.area
			s.ModbusTcp.Tags[0].Type = tc.typ

			err := ValidateSource(s)
			if tc.wantErr && err == nil {
				t.Errorf("%s of type %s was accepted", tc.area, tc.typ)
			}
			if !tc.wantErr && err != nil {
				t.Errorf("%s of type %s was refused: %v", tc.area, tc.typ, err)
			}
		})
	}
}

func TestAMultiWordTagMayNotRunPastTheAddressSpace(t *testing.T) {
	s := modbusSource()
	s.ModbusTcp.Tags[0].Type = ModbusTagTypeInt64 // four words
	s.ModbusTcp.Tags[0].Address = 65533           // 65533..65536

	if err := ValidateSource(s); err == nil {
		t.Error("an int64 at 65533 was accepted; three of its four registers " +
			"exist and the device would reject every poll forever")
	}

	s.ModbusTcp.Tags[0].Address = 65532 // 65532..65535, the last legal one
	if err := ValidateSource(s); err != nil {
		t.Errorf("an int64 at 65532 fits exactly and was refused: %v", err)
	}
}

func TestTwoTagsMayNotShareAName(t *testing.T) {
	s := modbusSource()
	s.ModbusTcp.Tags = append(s.ModbusTcp.Tags, s.ModbusTcp.Tags[0])
	if err := ValidateSource(s); err == nil {
		t.Error("two tags named the same were accepted; they publish to one " +
			"topic and the second reads as a correction of the first")
	}
}

func TestTwoSourcesMayNotShareAnId(t *testing.T) {
	a := opcuaSource()
	b := modbusSource()
	b.SourceId = a.SourceId

	err := ValidateConfig(GatewayConfig{Revision: 1, GatewayId: "gw1", Sources: []Source{a, b}})
	if err == nil {
		t.Error("two sources with one id were accepted; the source id is part " +
			"of the raw topic and of the per-source sequence numbers")
	}
}

func TestWordsForCoversEveryType(t *testing.T) {
	for _, typ := range []ModbusTagType{
		ModbusTagTypeBool, ModbusTagTypeInt16, ModbusTagTypeUint16,
		ModbusTagTypeInt32, ModbusTagTypeUint32, ModbusTagTypeFloat32,
		ModbusTagTypeInt64, ModbusTagTypeUint64, ModbusTagTypeFloat64,
	} {
		if WordsFor(typ) == 0 {
			t.Errorf("WordsFor(%s) = 0; a type with no width reads no registers "+
				"at all and the tag would be silently skipped", typ)
		}
	}
}

// The premise of this whole file: the schema alone CANNOT catch these. A
// source carrying two settings objects, or one that does not match its
// protocol, is valid JSON Schema — because the rule may not be written with
// oneOf or if/then, for the reason ValidateSource's comment gives. If this
// ever fails, the schema has grown a constraint it must not have, and
// go-jsonschema is quietly emitting interface{} somewhere.
func TestTheSchemaAcceptsWhatOnlyValidateSourceCanRefuse(t *testing.T) {
	for name, doc := range map[string]string{
		"two settings objects": `{"source_id":"s","protocol":"opcua",` +
			`"opcua":{"endpoint":"opc.tcp://x:4840","security_policy":"None","security_mode":"None","tags":["ns=2;s=T"]},` +
			`"modbus_tcp":{"host":"10.0.0.5","tags":[{"name":"t","area":"coil","address":0,"type":"bool"}]}}`,
		"block does not match protocol": `{"source_id":"s","protocol":"opcua",` +
			`"modbus_tcp":{"host":"10.0.0.5","tags":[{"name":"t","area":"coil","address":0,"type":"bool"}]}}`,
		"no block at all": `{"source_id":"s","protocol":"modbus_tcp"}`,
		// The schema cannot tie `type` to `payload` without an if/then, which
		// go-jsonschema turns into interface{} while the runtime validator
		// honours it -- the generator defect this repository works around
		// everywhere. So both of these validate and only ValidateSource sees
		// them.
		"a json payload with no declared type": `{"source_id":"s","protocol":"mqtt",` +
			`"mqtt":{"broker":"mqtts://b:8883","topic_filter":"factory/#","payload":"json_value"}}`,
		"raw_string declared as a number": `{"source_id":"s","protocol":"mqtt",` +
			`"mqtt":{"broker":"mqtts://b:8883","topic_filter":"factory/#","payload":"raw_string","type":"Double"}}`,
		"a filter that reaches raw/": `{"source_id":"s","protocol":"mqtt",` +
			`"mqtt":{"broker":"mqtts://b:8883","topic_filter":"#","payload":"raw_string"}}`,
	} {
		t.Run(name, func(t *testing.T) {
			full := []byte(`{"revision":1,"gateway_id":"gw1","sources":[` + doc + `]}`)

			if err := ValidateBytes("gateway-config", full); err != nil {
				t.Fatalf("the schema rejected this, so the test's premise is wrong "+
					"and the schema may have grown a oneOf: %v", err)
			}

			var cfg GatewayConfig
			if err := json.Unmarshal(full, &cfg); err != nil {
				t.Fatalf("decode: %v", err)
			}
			if err := ValidateConfig(cfg); err == nil {
				t.Error("ValidateConfig accepted it; nothing else in the system will catch this")
			}
		})
	}
}

// WordsFor decides how many registers a read asks for. A width that is too
// small reads the low half of a value and returns it as the whole number --
// plausible, wrong, and silent, which is the failure mode this whole protocol
// invites. Nothing else in the system can catch it, so the widths are pinned
// here one by one rather than inferred inside a span check.
func TestEveryModbusTypeHasItsRealRegisterWidth(t *testing.T) {
	for _, tc := range []struct {
		typ   ModbusTagType
		words int
	}{
		{ModbusTagTypeBool, 1},
		{ModbusTagTypeInt16, 1},
		{ModbusTagTypeUint16, 1},
		{ModbusTagTypeInt32, 2},
		{ModbusTagTypeUint32, 2},
		{ModbusTagTypeFloat32, 2},
		{ModbusTagTypeInt64, 4},
		{ModbusTagTypeUint64, 4},
		{ModbusTagTypeFloat64, 4},
	} {
		if got := WordsFor(tc.typ); got != tc.words {
			t.Errorf("WordsFor(%s) = %d registers, want %d", tc.typ, got, tc.words)
		}
	}

	// A type WordsFor does not know gets 0, which validateModbus refuses. The
	// alternative -- guessing one register -- would read the low half of a
	// 32-bit value and return it as the whole number.
	if got := WordsFor(ModbusTagType("int128")); got != 0 {
		t.Errorf("WordsFor on an unknown type = %d, want 0 so the config is refused", got)
	}
	if err := ValidateSource(Source{
		SourceId: "plc",
		Protocol: SourceProtocolModbusTcp,
		ModbusTcp: &ModbusTcpSettings{
			Host: "10.0.0.5",
			Tags: []ModbusTag{{
				Name: "t", Area: ModbusTagAreaHoldingRegister,
				Address: 0, Type: ModbusTagType("int128"),
			}},
		},
	}); err == nil {
		t.Error("a tag of a type with no known width must be refused, not read as one register")
	}

	// Every type the schema allows must be accounted for. A type added to the
	// schema and not here would get 0 from the default branch, and the check
	// above would then refuse a configuration the schema accepts.
	for _, v := range enumValues_ModbusTagType {
		typ := ModbusTagType(v.(string))
		if WordsFor(typ) == 0 {
			t.Errorf("type %q has no register width", typ)
		}
	}
}

// The span check has to use each type's own width, not one width for all of
// them. A 32-bit tag two registers from the end runs past it; a 16-bit tag at
// the same address does not.
func TestTheSpanCheckUsesTheTypesOwnWidth(t *testing.T) {
	span := func(typ ModbusTagType, address int) error {
		return ValidateSource(Source{
			SourceId: "plc",
			Protocol: SourceProtocolModbusTcp,
			ModbusTcp: &ModbusTcpSettings{
				Host: "10.0.0.5",
				Tags: []ModbusTag{{
					Name: "t", Area: ModbusTagAreaHoldingRegister,
					Address: address, Type: typ,
				}},
			},
		})
	}

	if err := span(ModbusTagTypeUint16, 65535); err != nil {
		t.Errorf("a one-register tag in the last register is legal: %v", err)
	}
	if err := span(ModbusTagTypeUint32, 65535); err == nil {
		t.Error("a two-register tag starting in the last register must be refused")
	}
	if err := span(ModbusTagTypeUint32, 65534); err != nil {
		t.Errorf("a two-register tag in the last two registers is legal: %v", err)
	}
	if err := span(ModbusTagTypeFloat64, 65533); err == nil {
		t.Error("a four-register tag with three registers left must be refused")
	}
}
