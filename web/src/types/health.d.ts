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
   * What the sending service has to say about each of its routes, keyed by route key.
   */
  routes?: {
    [k: string]: RouteHealth;
  };
  /**
   * Largest absolute difference between gateway time and source timestamp observed in the last 10 s.
   */
  clock_skew_ms?: number;
  /**
   * Revision of the configuration the service is running.
   */
  config_revision?: number;
  /**
   * Model revisions this service has loaded and is running, in load order. The modelling engine takes up a newly activated revision a moment later and refuses one it cannot run, so a revision marked active in the database may not be the one running; this is the only thing that says which is. Absent means the service does not answer the question -- a gateway never does, and neither does a last will, because a dead service runs nothing and a retained list would go on claiming it does. An empty array is an answer: loaded nothing.
   */
  revisions?: string[];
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
  /**
   * When it last sent a new value, by the clock of this service. Absent when it has sent none since this service started. A source sends a value when it changes, so a quiet one can be well.
   */
  last_value?: string;
  /**
   * Why the source is not connected, as the device or the network said it on the last attempt. Never holds a password. Absent while it is connected, and before the first attempt has ended.
   */
  error?: string;
}
export interface RouteHealth {
  /**
   * Messages on disk that the destination has not accepted yet.
   */
  waiting: number;
  /**
   * When the oldest of them arrived here. Absent when none waits.
   */
  oldest?: string;
  /**
   * When the destination last accepted something, since this service started.
   */
  delivered_at?: string;
  /**
   * When the attempts began to fail. Absent while they succeed.
   */
  failing_since?: string;
  /**
   * What the destination or the network said on the last attempt. Never holds a password or a webhook's address.
   */
  error?: string;
  /**
   * Messages the destination refused while accepting others. They are not sent again.
   */
  set_aside: number;
  /**
   * Messages lost because the queue reached its limit.
   */
  dropped: number;
}
