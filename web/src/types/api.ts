// The read API's own response shapes.
//
// The wire contracts in this directory are generated from `schemas/`; these are
// not, because they are the API's shape rather than a message on the broker.
// Where a field carries a value from the broker it reuses the generated type,
// so the two cannot drift.

import type { Health } from "./health";
import type { Source } from "./gateway-config";
import type { UnsEnvelope } from "./uns-envelope";

/** Everything the API serves carries the age of what it is serving. */
export interface Aged<T> {
  value: T;
  /** Seconds between the reading's event time and the moment it was stored. */
  age_s: number;
}

export type Protocol = "opcua" | "modbus_tcp" | "mqtt";

export interface GatewaySummary {
  gateway_id: string;
  /** From retained `_meta/<gw>/health`, so this is current, not stored. */
  health: Health | null;
  /** Revision on `config/<gw>/desired`. */
  desired_revision: number | null;
  /** Revision the gateway reports running on `config/<gw>/reported`. */
  reported_revision: number | null;
  /** desired and reported disagree: the gateway has not adopted the config. */
  config_mismatch: boolean;
  sources: SourceSummary[];
}

export interface SourceSummary {
  source_id: string;
  protocol: Protocol;
  /** Where it collects from, rendered for display: an endpoint, host or filter. */
  address: string;
  connected: boolean | null;
  since: string | null;
  tag_count: number;
  /** The source as configured, for the detail panel. */
  config: Source;
}

/** One node of the contextualised tree. Leaves carry a value. */
export interface TreeNode {
  /** The last path segment. */
  name: string;
  /** The full UNS topic for a leaf, or the subtree prefix for a branch. */
  path: string;
  children: TreeNode[];
  /** Leaves only. */
  reading: Reading | null;
  /** Worst quality anywhere beneath this node, so a branch can show a lamp. */
  worst_quality: Quality;
  leaf_count: number;
}

export type Quality = "good" | "stale" | "bad";

export interface Reading {
  path: string;
  value: UnsEnvelope["value"];
  unit: string | null;
  quality: Quality;
  /** Event time, as the envelope carried it. */
  ts: string;
  /** The raw topic this was derived from. Lineage. */
  source: string;
  model: string;
  seq: number | null;
}

/** What the UI needs to be honest about how current the page is. */
export interface Freshness {
  /** Age of the newest health row when stored, in seconds. */
  historian_lag_s: number;
  /** When the API answered. */
  served_at: string;
}

export interface Overview {
  site: string;
  gateways: GatewaySummary[];
  freshness: Freshness;
}
