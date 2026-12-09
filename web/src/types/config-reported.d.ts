/**
 * A gateway's answer to a desired configuration, published retained to config/<gateway-id>/reported.
 */
export interface ConfigReported {
  /**
   * The revision of the desired configuration this reports on.
   */
  revision: number;
  /**
   * applied: running this revision. rejected: the payload failed to parse or validate. failed: valid but could not be applied; the previous configuration is still running.
   */
  status: "applied" | "rejected" | "failed";
  /**
   * When the gateway reached this outcome.
   */
  ts: string;
  /**
   * Why the revision was rejected or failed. Absent when status is applied.
   */
  error?: string;
}
