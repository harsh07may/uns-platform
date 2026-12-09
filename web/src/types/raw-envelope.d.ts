/**
 * One OPC UA value change as published by a gateway to raw/<gateway-id>/<source-id>/<node-id>.
 */
export interface RawEnvelope {
  /**
   * The tag value as reported by the source. Read it together with `type`, which says how to interpret it. Integral types are carried as JSON integers, never as floats, so a decoder must not route them through a 64-bit float, where magnitudes above 2^53 would change silently: `9007199254740993` would decode as `9007199254740992`. Exactness holds across the signed 64-bit range in both generated languages (Go: contracts.DecodeRawEnvelope, which honours `type`; Rust: the integer branch of the generated value enum, an i64). A UInt64 above 2^63-1 is the one residual gap: it is exact on the wire and in Go, and the historian reads it exactly because it decodes the JSON number directly, but it does not fit the generated Rust value enum and is stored as an exact decimal string rather than in samples.num_i64. `null` carries a value the gateway could not represent, always alongside `quality: "bad"`.
   */
  value: number | boolean | string | null;
  /**
   * The platform's own type vocabulary. The names are OPC UA's built-in data type names because OPC UA was the first protocol and the historian's stored rows carry them; they are the platform's spelling now, and every driver maps its protocol's types into this list. Integers must survive the mapping as integers: an Int64 or UInt64 above 2^53 becomes a different number the moment it passes through a float64, and the historian stores those two kinds in their own exact columns. Modbus TCP: bool -> Boolean, int16 -> Int16, uint16 -> UInt16, int32 -> Int32, uint32 -> UInt32, int64 -> Int64, uint64 -> UInt64, float32 -> Float, float64 -> Double. MQTT: a raw_string payload is String; a json_value or json_pointer payload takes the type the source's `type` setting declares, because a JSON number carries no width and guessing one per message would make a tag change type as its values move.
   */
  type:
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
   * good: the source reported a usable value. stale: last known value, source disconnected. bad: the source reported a fault, or the gateway could not represent the value.
   */
  quality: "good" | "stale" | "bad";
  /**
   * Source timestamp: when the value changed, as reported by the OPC UA server. Falls back to gw_ts when the server reports no source timestamp.
   */
  ts: string;
  /**
   * Gateway timestamp: when the gateway received the change.
   */
  gw_ts: string;
  /**
   * Per-source sequence number, starting at 1 and continuing across gateway restarts. Part of the dedup key (source, ts, seq).
   */
  seq: number;
}
