/**
 * Asks a gateway what a device offers, published to discover/<gateway-id>/request. NOT retained: an address space is a point-in-time answer about a device that may be reconfigured between asks, and a retained request would be redelivered to a gateway on every reconnect, so a browse nobody asked for would run after each outage. The gateway answers once on discover/<gateway-id>/response, carrying the same correlation_id.
 *
 * This carries a connection, not a source. A source is what gateway-config.schema.json defines, and its tag list is required with minItems 1 -- correctly, since a source with no tags collects nothing -- so a device nobody has chosen tags on yet cannot be expressed as one. What is needed to browse is strictly less than what is needed to collect, and that is the boundary here. The connection fields are therefore spelled twice, once per schema; discovery_parity_test.go holds the two spellings to each other, so a field added to one and not the other fails the build rather than drifting.
 *
 * The settings block is chosen by `protocol`, the same discriminated-sibling shape gateway-config uses, and for the same reason: neither go-jsonschema nor cargo-typify can express a union. modbus_tcp has no discovery -- see the response schema -- so its block is there for `connect` alone.
 */
export interface DiscoveryRequest {
  /**
   * Which gateway is being asked. Present although the topic already names it, so a request that reached the wrong gateway is refused rather than answered: the same reason gateway-config carries one.
   */
  gateway_id: string;
  /**
   * Echoed in the response. The asker matches answers by it and ignores any it is not waiting for, which is what makes two people browsing two devices at once safe.
   */
  correlation_id: string;
  /**
   * The source id this connection would be configured under. Carried so the answer can be shown against the right card in an editor; the gateway does not look it up in the configuration it is running, and discovery never touches that configuration.
   */
  source_id: string;
  /**
   * Which driver would collect from this source, and which settings object applies.
   */
  protocol: "opcua" | "modbus_tcp" | "mqtt";
  /**
   * What is being asked. `browse` lists what the device offers. `connect` opens a connection, closes it and lists nothing: it answers whether the settings work, before anybody saves them.
   */
  mode?: "browse" | "connect";
  /**
   * Where to browse from. An OPC UA node id, empty or absent for the Objects folder. Meaningless for the other protocols, which return a flat list.
   */
  path?: string;
  opcua?: OpcuaConnection;
  mqtt?: MqttConnection;
  modbus_tcp?: ModbusTcpConnection;
}
/**
 * Enough of an OPC UA server to open a read-only session and browse it. The collection settings -- tags, sampling_interval_ms, queue_size -- are deliberately absent: nothing is being collected.
 */
export interface OpcuaConnection {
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
   * OPC UA user for the read-only session.
   */
  username?: string;
  /**
   * Name of the environment variable holding that user's password. The password itself never appears in a request, which is also why a request may be published to a broker and logged.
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
/**
 * A foreign broker to observe. Discovery here is observation, not enumeration: MQTT has no way to ask a broker what topics exist, so the gateway subscribes to the filter for a bounded window and reports what actually arrived. A topic that is quiet during the window is not discovered, which is a property of the protocol and is said plainly in the UI rather than worked around.
 */
export interface MqttConnection {
  /**
   * Foreign broker URL. mqtt:// sends any credentials in the clear and is accepted only when the gateway runs with GW_ALLOW_INSECURE=1.
   */
  broker_url: string;
  /**
   * What to subscribe to while observing. A browse needs one; a `connect` may leave it out, because a broker can be tried before anybody has chosen its topics, and then subscribes to nothing. Subject to the same reserved-namespace rule as a configured source: a filter that can reach raw/, _meta/ or config/ is refused, because observing this platform's own traffic is not device discovery.
   */
  topic_filter?: string;
  /**
   * Username for the foreign broker.
   */
  username?: string;
  /**
   * Name of the environment variable holding that password.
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
   * How long to listen. Bounded at both ends: too short discovers nothing on a slow line, and an unbounded window would let one request hold a subscription on a foreign broker indefinitely. The ceiling is set below the gateway's own discovery budget (discover.Budget) so that connecting and observing together still fit inside it, and that budget is in turn below the asker's timeout -- so the gateway answers, rather than the asker giving up on a browse that was still going to succeed.
   */
  observe_ms?: number;
}
/**
 * Where a Modbus TCP device is. Only for `connect`: Modbus has no discovery, so there is nothing to browse.
 */
export interface ModbusTcpConnection {
  /**
   * Hostname or IP of the device.
   */
  host: string;
  /**
   * TCP port. 502 is the registered Modbus port.
   */
  port?: number;
}
