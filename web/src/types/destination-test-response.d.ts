/**
 * The answer to a destination-test-request, published once to discover/egress/response, not retained.
 */
export interface DestinationTestResponse {
  gateway_id: string;
  correlation_id: string;
  ok: boolean;
  /**
   * Why not, as the destination or the network said it. Never holds a password or a webhook's address. Absent when ok.
   */
  error?: string;
}
