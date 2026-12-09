/**
 * A service's metrics snapshot, published every 10 s to _meta/<service-id>/metrics, not retained.
 */
export interface Metrics {
  /**
   * When the snapshot was taken.
   */
  ts: string;
  /**
   * Metric name to value. A map, so additionalProperties carries the value schema. Values are gauges and counters read as doubles; they are not expected to exceed 2^53.
   */
  values: {
    [k: string]: number;
  };
}
