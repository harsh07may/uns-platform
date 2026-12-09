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
   * OPC UA sources to subscribe to.
   *
   * @minItems 1
   */
  sources: [Source, ...Source[]];
}
/**
 * One OPC UA server and the tags to subscribe to on it.
 */
export interface Source {
  /**
   * Identifies the source within this gateway; appears in the raw topic and in per-source sequence numbers.
   */
  source_id: string;
  /**
   * OPC UA endpoint URL.
   */
  endpoint: string;
  /**
   * None is accepted only when the gateway runs with GW_ALLOW_INSECURE=1.
   */
  security_policy: "Basic256Sha256" | "None";
  /**
   * None is accepted only when the gateway runs with GW_ALLOW_INSECURE=1.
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
   * Requested sampling interval for this source's tags. 0 asks the server for its fastest. It governs sampling only: the subscription's publishing interval is fixed and short, so raising this adds no delay for the other tags in the source. The p95 latency target excludes this interval.
   */
  sampling_interval_ms?: number;
  /**
   * Monitored-item queue size, so short pulses between samples are not lost.
   */
  queue_size?: number;
}
