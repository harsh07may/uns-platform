/**
 * The product configuration a gateway runs, delivered retained on config/<gateway-id>/desired.
 */
export interface GatewayConfig {
  /**
   * Monotonic revision. A gateway ignores a revision at or below the one it is running.
   */
  revision: number;
  /**
   * The gateway this configuration is for. Must match the gateway's own id, which is set from the environment.
   */
  gateway_id: string;
  /**
   * The sources to collect from. One protocol each. Empty means collect nothing, which is what is left when the last device is taken away.
   */
  sources: Source[];
}
/**
 * One source and the points to collect from it. `protocol` names the driver; the settings object of the same name carries everything specific to it. Exactly one settings object may be present and it must be the one `protocol` names -- a rule this schema deliberately does NOT express with oneOf or if/then. go-jsonschema silently drops every oneOf branch and emits interface{} for if/then, so a document would validate against the runtime validator and then be stripped of the fields its branch carried, with no error anywhere. contracts.ValidateSource enforces it by hand. See the working agreement in CLAUDE.md.
 */
export interface Source {
  /**
   * Identifies the source within this gateway; appears in the raw topic and in per-source sequence numbers.
   */
  source_id: string;
  /**
   * Which driver collects from this source, and which settings object applies.
   */
  protocol: "opcua" | "modbus_tcp" | "mqtt";
  opcua?: OpcuaSettings;
  modbus_tcp?: ModbusTcpSettings;
  mqtt?: MqttSettings;
}
/**
 * An OPC UA server and the node ids to subscribe to on it.
 */
export interface OpcuaSettings {
  /**
   * OPC UA endpoint URL.
   */
  endpoint: string;
  /**
   * None is refused unless allow_unencrypted is set, or the gateway runs with GW_ALLOW_INSECURE=1.
   */
  security_policy: "Basic256Sha256" | "None";
  /**
   * None is refused unless allow_unencrypted is set, or the gateway runs with GW_ALLOW_INSECURE=1.
   */
  security_mode: "SignAndEncrypt" | "None";
  /**
   * Node IDs to monitor.
   *
   * @minItems 1
   */
  tags: [string, ...string[]];
  /**
   * OPC UA user for the read-only session.
   */
  username?: string;
  /**
   * Name of the environment variable holding that user's password. The password itself never appears in configuration.
   */
  password_env?: string;
  /**
   * That user's password, encrypted with a key that only the control API and the runtimes hold. What is on the broker, in the database or in a backup is this, and never the password.
   */
  password_sealed?: string;
  /**
   * Somebody accepted that this device is read without encryption. Without it, a connection that offers none is refused.
   */
  allow_unencrypted?: boolean;
  /**
   * Requested sampling interval for this source's tags. 0 asks the server for its fastest. It governs sampling only: the subscription's publishing interval is fixed and short, so raising this adds no delay for the other tags in the source. The p95 latency target excludes this interval.
   */
  sampling_interval_ms?: number;
  /**
   * Monitored-item queue size, so short pulses between samples are not lost.
   */
  queue_size?: number;
}
/**
 * A Modbus TCP device and the registers to poll. Modbus has no subscriptions and no discovery: the gateway polls, and a register map is a document the person must supply, which is why every tag states its own type and word order.
 */
export interface ModbusTcpSettings {
  /**
   * Hostname or IP of the device.
   */
  host: string;
  /**
   * TCP port. 502 is the registered Modbus port.
   */
  port?: number;
  /**
   * Modbus unit (slave) id. Gateways bridging serial devices use it to address them; a native TCP device usually ignores it, and 1 is the convention.
   */
  unit_id?: number;
  /**
   * How often to read every tag. Modbus reports nothing on its own, so this is the only thing that decides how current a value can be. A pulse shorter than this interval is not observed at all.
   */
  poll_interval_ms?: number;
  /**
   * How long to wait for one response before treating the device as unreachable.
   */
  timeout_ms?: number;
  /**
   * Largest contiguous block to request at once. 125 is the protocol's own limit for holding and input registers; lower it for devices that cannot manage it.
   */
  max_registers_per_read?: number;
  /**
   * The registers to poll.
   *
   * @minItems 1
   */
  tags: [ModbusTag, ...ModbusTag[]];
}
/**
 * One Modbus point. Nothing about its meaning is on the wire, so everything needed to read the value is stated here -- and only that. Scaling is deliberately absent: a device publishing tenths of a unit is handled by the model's `scale` transform, not here, because `raw/` carries what the register held and nothing else. Scaling in both places is how a value gets scaled twice, and the second application leaves no trace.
 */
export interface ModbusTag {
  /**
   * Identifies the point within this source and appears in the raw topic. Modbus addresses carry no names, so one is given here; without it every tag would be published as a bare number.
   */
  name: string;
  /**
   * Which of the four Modbus address spaces to read. coil and discrete_input are single bits; holding_register and input_register are 16-bit words. The spaces are separate: address 0 means a different thing in each.
   */
  area: "coil" | "discrete_input" | "holding_register" | "input_register";
  /**
   * Zero-based address within the area, as it goes on the wire. NOT the 4xxxx-style number printed in many device manuals: holding register 40001 in a manual is address 0 here.
   */
  address: number;
  /**
   * How to read the words at that address, in the platform's own type vocabulary. bool is the only type valid for coil and discrete_input. The others span one word (int16, uint16), two (int32, uint32, float32) or four (int64, uint64, float64), read from consecutive addresses.
   */
  type: "bool" | "int16" | "uint16" | "int32" | "uint32" | "int64" | "uint64" | "float32" | "float64";
  /**
   * Order of the 16-bit words for a type spanning more than one. Modbus fixes the byte order inside a word and says nothing about the order of words, so devices differ and there is no way to detect it: the wrong choice returns a plausible wrong number rather than an error. big is high word first, which most devices use; little is low word first, sometimes called word-swapped. Ignored for single-word types.
   */
  word_order?: "big" | "little";
}
/**
 * A foreign MQTT broker to collect from. Outbound only: the gateway subscribes to someone else's broker and republishes what it finds into raw/.
 */
export interface MqttSettings {
  /**
   * URL of the foreign broker, mqtt:// or mqtts://.
   */
  broker: string;
  /**
   * What to subscribe to there. It is validated against this platform's own namespaces: a filter that could match raw/, _meta/ or config/ is refused, because a gateway subscribing to its own broker's namespaces would republish the platform's traffic as device data and feed it back to itself.
   */
  topic_filter: string;
  /**
   * How to read a message body. json_value takes the whole body as one value; json_pointer takes the field named by `pointer`; raw_string takes the bytes as a string.
   */
  payload: "json_value" | "json_pointer" | "raw_string";
  /**
   * RFC 6901 JSON pointer, required when payload is json_pointer.
   */
  pointer?: string;
  /**
   * The platform type to publish the value as. Required when payload is json_value or json_pointer: the declared type is what the gateway checks the message against, and a value whose JSON type disagrees with it is published as a null with quality bad rather than coerced. Must be absent or String when payload is raw_string, which has no JSON type to disagree with. There is deliberately no default -- a defaulted Double would silently decide what a foreign broker's messages are.
   */
  type?: "Boolean" | "Int64" | "Double" | "String";
  /**
   * User on the foreign broker.
   */
  username?: string;
  /**
   * Name of the environment variable holding that user's password. The password itself never appears in configuration.
   */
  password_env?: string;
  /**
   * That user's password, encrypted with a key that only the control API and the runtimes hold. What is on the broker, in the database or in a backup is this, and never the password.
   */
  password_sealed?: string;
  /**
   * Somebody accepted that this device is read without encryption. Without it, a connection that offers none is refused.
   */
  allow_unencrypted?: boolean;
}
