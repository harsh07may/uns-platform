/**
 * What a gateway found, published once to discover/<gateway-id>/response. NOT retained, for the same reason the request is not: an address space is a point-in-time answer, and a retained one would hand the next asker a device's shape as it was before someone rewired it.
 *
 * One `nodes` array for every protocol, rather than a per-protocol result block. An OPC UA node and an observed MQTT topic are the same thing to the person reading them -- something collectable, with an address, a name, maybe a declared type and maybe a current value -- and the one field that made them look different, a sample payload, is simply absent for OPC UA. `protocol` stays, to say how the list was obtained, which is what the UI explains to the person; it does not select a different shape.
 *
 * The pairing that matters is `status` against `error`: a successful discovery carries no error, an unsuccessful one carries one and finds nothing. As everywhere in this repository, that pairing is NOT written with oneOf or if/then -- see gateway-config.schema.json -- and is enforced by hand in contracts.ValidateDiscoveryResponse.
 *
 * `nodes` is REQUIRED, and an empty array is the answer when nothing was found, rather than the field being absent. That is a generator constraint, not a preference: for an optional array go-jsonschema emits `omitempty` and cargo-typify emits `skip_serializing_if = "Vec::is_empty"`, so an empty list and an absent field serialise identically. A rule of the form "present when status is ok" would therefore be violated by the gateway's own correct message about an empty folder -- the same class of silent generator defect as the oneOf one, recorded in CLAUDE.md.
 */
export interface DiscoveryResponse {
  /**
   * Which gateway answered.
   */
  gateway_id: string;
  /**
   * Copied from the request. An asker ignores a response whose id it is not waiting for.
   */
  correlation_id: string;
  /**
   * Copied from the request, so an editor can show the answer against the right card.
   */
  source_id: string;
  /**
   * Copied from the request. How the list was obtained: opcua by browsing the address space, mqtt by observing a filter, modbus_tcp not at all.
   */
  protocol: "opcua" | "modbus_tcp" | "mqtt";
  /**
   * ok: the gateway reached the device and `nodes` is what it found, which may legitimately be empty. refused: this gateway will not do this, and never would -- modbus_tcp has no discovery, and an insecure connection without the gateway-wide opt-in cannot succeed. failed: it tried and could not, which is worth retrying.
   */
  status: "ok" | "refused" | "failed";
  /**
   * When the gateway finished discovering.
   */
  ts: string;
  /**
   * The path actually browsed, echoed so a UI assembling a tree knows which level it just received even if the request's `path` was empty and the gateway substituted the Objects folder.
   */
  path?: string;
  /**
   * Why, in words meant for the person onboarding the device. Present when status is refused or failed, absent when it is ok.
   */
  error?: string;
  /**
   * Whether `nodes` was cut short at the gateway's own limit. A folder with a hundred thousand children is a real thing on a large server, and a browse that returned all of them would be a message no broker should carry; saying so is better than a list that silently stops.
   */
  truncated?: boolean;
  /**
   * What was found, in the order the device reported it. Empty when status is refused or failed, and legitimately empty when status is ok: a folder with no children, or a filter on which nothing was published during the window. Required, never absent -- see this schema's own description for why an optional array could not express that.
   *
   * @maxItems 5000
   */
  nodes: DiscoveredNode[];
}
/**
 * One thing a source offers.
 */
export interface DiscoveredNode {
  /**
   * The address in the protocol's own spelling -- an OPC UA node id, an MQTT topic -- ready to be put in a tag list unchanged. The same string a raw topic would carry, so what a person picks here is what lineage will show later.
   */
  address: string;
  /**
   * What to show a person. The OPC UA browse name or display name; for MQTT, the topic. May be empty if the device offers nothing better than the address.
   */
  name: string;
  /**
   * The platform's own type vocabulary, as raw-envelope.schema.json spells it. Absent when the source does not declare one, or declares one this platform has no representation for -- an OPC UA structure, say. A node with no type can still be collected; the gateway will report whatever arrives.
   */
  data_type?:
    | "Boolean"
    | "SByte"
    | "Byte"
    | "Int16"
    | "UInt16"
    | "Int32"
    | "UInt32"
    | "Int64"
    | "UInt64"
    | "Float"
    | "Double"
    | "String"
    | "DateTime";
  /**
   * Whether browsing this address would return more. Lets a UI draw an expandable tree without a speculative browse of every leaf.
   */
  has_children: boolean;
  /**
   * Whether this node carries a value, as opposed to being only a folder. A node can be both: an OPC UA object with a Value attribute and children under it.
   */
  readable: boolean;
  /**
   * A value seen at this address while discovering, as text, truncated. Present only for discovery by observation -- MQTT -- where the payload is the only evidence of what a topic carries. Absent for OPC UA, where browsing reads the address space and not the values: a browse must not read a device's process values, because on some servers a read has side effects and on all of them it is work nobody asked for.
   */
  sample?: string;
  /**
   * How many messages arrived at this address during the observation window. Present only with `sample`. A topic seen once in three seconds and one seen four hundred times are different things to someone choosing what to collect.
   */
  seen?: number;
}
