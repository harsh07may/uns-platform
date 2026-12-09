/**
 * A service's health, published retained to _meta/<service-id>/health and used as that service's MQTT last will.
 */
export interface Health {
  /**
   * online: the service is running. offline: published by the service on shutdown, or by the broker as the last will.
   */
  status: "online" | "offline";
  /**
   * When this health state was observed.
   */
  ts: string;
  /**
   * Build version of the service.
   */
  version: string;
  /**
   * Per-source connection state, keyed by source id. A map, so additionalProperties carries the value schema.
   */
  sources?: {
    [k: string]: SourceHealth;
  };
  /**
   * Largest absolute difference between gateway time and source timestamp observed in the last 10 s.
   */
  clock_skew_ms?: number;
  /**
   * Revision of the configuration the service is running.
   */
  config_revision?: number;
}
export interface SourceHealth {
  /**
   * Whether the source session is up.
   */
  connected: boolean;
  /**
   * When the source last entered this state.
   */
  since: string;
}
