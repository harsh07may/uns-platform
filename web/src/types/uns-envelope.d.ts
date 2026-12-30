/**
 * One modelled attribute value published to the UNS tree.
 */
export interface UnsEnvelope {
  /**
   * The modelled value. Integral values are carried as JSON integers, never as floats, and are exact across the signed 64-bit range; a decoder must not route them through a 64-bit float. Unlike the raw envelope this carries no `type`, so a decoder keys off the JSON literal: an integral literal stays an integer.
   */
  value: number | boolean | string | null;
  /**
   * Quality carried through from the source, or stale when the source's gateway is offline.
   */
  quality: "good" | "stale" | "bad";
  /**
   * Event time of the value, carried through from the source.
   */
  ts: string;
  /**
   * When the runtime read the value, by the clock of this side. ts is the device's own clock, which can be wrong, so this and not ts says whether a value is late. For a value the engine read back from history it is when it was stored. Absent where nothing was read, as for a KPI.
   */
  gw_ts?: string;
  /**
   * The raw topic this value was derived from.
   */
  source: string;
  /**
   * The model revision that produced this value.
   */
  model: string;
  /**
   * Per-topic publication counter. A redelivery repeats it; a recomputation increments it, so the recomputed value is stored beside the original instead of being discarded as a duplicate.
   */
  seq?: number;
  /**
   * Engineering unit, when the model declares one.
   */
  unit?: string;
}
