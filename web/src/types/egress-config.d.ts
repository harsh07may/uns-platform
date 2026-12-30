/**
 * What the sending service runs: where data can go, and which part of the tree goes there. Compiled by the control API from its tables and delivered retained on config/egress/desired. The rules a generated schema cannot express are in contracts.ValidateEgress.
 */
export interface EgressConfig {
  /**
   * Goes up with every change. A revision at or below the one running is ignored.
   */
  revision: number;
  destinations: Destination[];
  routes: Route[];
}
/**
 * Somewhere data can be sent. `kind` names the settings object that must be there, and the only one.
 */
export interface Destination {
  key: string;
  kind: "mqtt" | "webhook" | "postgres" | "email";
  mqtt?: MqttDestination;
  webhook?: WebhookDestination;
  postgres?: PostgresDestination;
  email?: EmailDestination;
}
/**
 * Another MQTT broker. Each value is published there retained, at QoS 1.
 */
export interface MqttDestination {
  /**
   * Its URL, mqtt:// or mqtts://.
   */
  broker: string;
  /**
   * Put before every topic, without a slash at the end. Absent, the topics are the same there as here.
   */
  topic_prefix?: string;
  username?: string;
  /**
   * The password, encrypted with a key only the control API and this service hold.
   */
  password_sealed?: string;
  /**
   * PEM of the authority that signed its certificate, when that is a private one.
   */
  ca_certificate?: string;
  /**
   * Somebody accepted that this is sent without encryption.
   */
  allow_unencrypted?: boolean;
}
/**
 * An HTTP address that takes a POST of a JSON list.
 */
export interface WebhookDestination {
  /**
   * The whole address. In many services it is itself the secret, so it is never logged.
   */
  url: string;
  /**
   * basic sends the username and the password; bearer sends the password as a token.
   */
  sign_in?: "none" | "basic" | "bearer";
  username?: string;
  /**
   * The password or the token, encrypted with a key only the control API and this service hold.
   */
  password_sealed?: string;
  /**
   * PEM of the authority that signed its certificate, when that is a private one.
   */
  ca_certificate?: string;
  /**
   * Somebody accepted that this is sent without encryption.
   */
  allow_unencrypted?: boolean;
}
/**
 * A table in a PostgreSQL database. It is created when it is not there.
 */
export interface PostgresDestination {
  host: string;
  port?: number;
  database: string;
  /**
   * Its name, after the schema's name and a dot where it is not in the default one.
   */
  table?: string;
  username: string;
  /**
   * The password, encrypted with a key only the control API and this service hold.
   */
  password_sealed?: string;
  /**
   * PEM of the authority that signed its certificate, when that is a private one.
   */
  ca_certificate?: string;
  /**
   * Connect without encryption, which somebody accepted. PostgreSQL has no address that says which, so this is the whole choice.
   */
  allow_unencrypted?: boolean;
}
/**
 * People, by way of a mail server. It takes alarms and no values.
 */
export interface EmailDestination {
  /**
   * The mail server.
   */
  host: string;
  port?: number;
  /**
   * starttls begins in the open and is encrypted before anything is said, or ends. tls is encrypted from the start, usually on port 465.
   */
  security?: "starttls" | "tls";
  /**
   * The address it comes from.
   */
  from: string;
  /**
   * Who gets it. Each gets a mail of their own.
   *
   * @minItems 1
   * @maxItems 50
   */
  to: [string, ...string[]];
  username?: string;
  /**
   * The password, encrypted with a key only the control API and this service hold.
   */
  password_sealed?: string;
  /**
   * PEM of the authority that signed its certificate, when that is a private one.
   */
  ca_certificate?: string;
  /**
   * Somebody accepted that this is sent without encryption, whatever security says. There is no signing in then.
   */
  allow_unencrypted?: boolean;
}
/**
 * Which part of the tree goes to which destination, and how. Everything is required: an optional `enabled` that is false, or an interval of 0, is left out when Go writes the document and would be read back as the default. The three about alarms came later and may be absent: their defaults are what Go leaves out.
 */
export interface Route {
  /**
   * Names the route's queue on disk, so a key is never used for a second route.
   */
  key: string;
  /**
   * The key of the destination it sends to.
   */
  destination: string;
  /**
   * An MQTT topic filter below the site. For a route that carries alarms it is _alarm/notice.
   */
  filter: string;
  /**
   * envelope is this platform's own message. flat is path, value, ts and quality. A PostgreSQL destination has columns and ignores it. slack and teams are for alarms to a webhook, in words.
   */
  format: "envelope" | "flat" | "slack" | "teams";
  /**
   * Send as soon as this many values wait.
   */
  batch_size: number;
  /**
   * Send as soon as the oldest value has waited this long.
   */
  interval_ms: number;
  /**
   * Off, it takes nothing new and keeps what already waits.
   */
  enabled: boolean;
  /**
   * What it takes: part of the tree, or notices of alarms.
   */
  carries?: "values" | "alarms";
  /**
   * Of alarms: those that are at least this serious.
   */
  least_severity?: "info" | "warning" | "critical";
  /**
   * Of alarms: not when they are over.
   */
  began_only?: boolean;
}
