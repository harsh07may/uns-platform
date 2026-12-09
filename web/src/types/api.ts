// The read API's own response shapes.
//
// The wire contracts in this directory are generated from `schemas/`; these are
// not, because they are the API's shape rather than a message on the broker.
// Where a field carries a value from the broker it reuses the generated type,
// so the two cannot drift.

import type { Health } from "./health";
import type { Source } from "./gateway-config";
import type { UnsEnvelope } from "./uns-envelope";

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
  /**
   * Why they disagree, in sentences to show. Empty when they agree.
   *
   * More than a revision comparison: a gateway can report the revision it was
   * given and still not be collecting a source in it.
   */
  mismatch_detail: string[];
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
  /**
   * Seconds between that event time and the moment the API answered.
   *
   * Served, not computed here. Subtracting `ts` from the browser's clock
   * would make a laptop a minute out show every tag a minute stale — the age
   * is a fact about the data, and only the API knows it.
   */
  age_s: number;
  /** The raw topic this was derived from. Lineage. */
  source: string;
  model: string;
  seq: number | null;
}

/** What the UI needs to be honest about how current the page is. */
export interface Freshness {
  /**
   * Age of the newest stored health row, in seconds. Negative when nothing is
   * stored at all — which is not the same as being caught up.
   */
  historian_lag_s: number;
  /** When the API answered. */
  served_at: string;
}

export interface ModelSummary {
  revision: string;
  root: string;
  attribute_count: number;
  rule_count: number;
  events: string[];
}

export interface Overview {
  site: string;
  gateways: GatewaySummary[];
  /** One per model attribute that has a stored value. */
  readings: Reading[];
  models: ModelSummary[];
  freshness: Freshness;
}
