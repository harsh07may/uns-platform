/**
 * Asks the sending service whether a destination could be sent to, before or after it is saved. Published once to discover/egress/request, not retained: a retained one would be tried again on every reconnect.
 */
export interface DestinationTestRequest {
  /**
   * Who is asked.
   */
  gateway_id: string;
  /**
   * Copied into the answer.
   */
  correlation_id: string;
  /**
   * One entry of egress-config's `destinations`, and held to that schema by whoever reads this one. A $ref to another file cannot be generated from, and a second copy of three kinds of settings would drift from the first.
   */
  destination: {};
}
