import { useEffect, useState } from "react";
import type { GatewaySummary, ModelSummary, Overview, Reading } from "../types/api";
import { send, shouldRaiseGate } from "./client";
import { rawFixture } from "./fixture.generated";

export type Origin = "api" | "fixture";

export type { ModelSummary };

export interface Snapshot extends Overview {
  origin: Origin;
}

const iso = (msAgo: number) => new Date(Date.now() - msAgo).toISOString();

/**
 * Turns the generated fixture's ages into timestamps at the moment it is read.
 *
 * The fixture carries ages rather than timestamps on purpose: baked timestamps
 * made every tag read as however old the bundle was, so a console meant to show
 * data arriving looked frozen the moment it was built.
 */
function materialise(): Snapshot {
  const f = rawFixture as unknown as {
    site: string;
    gateways: {
      gateway_id: string;
      health: { status: "online" | "offline"; age_ms: number; version: string;
        sources: Record<string, { connected: boolean; up_ms: number }>;
        clock_skew_ms: number; config_revision: number };
      desired_revision: number;
      reported_revision: number;
      config_mismatch: boolean;
      mismatch_detail: string[];
      sources: { source_id: string; protocol: string; address: string; connected: boolean;
        up_ms: number; tag_count: number; config: unknown }[];
    }[];
    readings: { path: string; value: Reading["value"]; unit: string | null;
      quality: Reading["quality"]; age_ms: number; source: string; model: string; seq: number }[];
    models: ModelSummary[];
    freshness: { historian_lag_s: number };
  };

  const gateways: GatewaySummary[] = f.gateways.map((g) => ({
    gateway_id: g.gateway_id,
    health: {
      status: g.health.status,
      ts: iso(g.health.age_ms),
      version: g.health.version,
      sources: Object.fromEntries(
        Object.entries(g.health.sources).map(([id, s]) => [
          id,
          { connected: s.connected, since: iso(s.up_ms) },
        ]),
      ),
      clock_skew_ms: g.health.clock_skew_ms,
      config_revision: g.health.config_revision,
    },
    desired_revision: g.desired_revision,
    reported_revision: g.reported_revision,
    config_mismatch: g.config_mismatch,
    mismatch_detail: g.mismatch_detail,
    sources: g.sources.map((s) => ({
      source_id: s.source_id,
      protocol: s.protocol as GatewaySummary["sources"][number]["protocol"],
      address: s.address,
      connected: s.connected,
      since: iso(s.up_ms),
      tag_count: s.tag_count,
      config: s.config as GatewaySummary["sources"][number]["config"],
    })),
  }));

  return {
    site: f.site,
    gateways,
    models: f.models,
    readings: f.readings.map((r) => ({
      path: r.path,
      value: r.value,
      unit: r.unit,
      quality: r.quality,
      ts: iso(r.age_ms),
      age_s: r.age_ms / 1000,
      source: r.source,
      model: r.model,
      seq: r.seq,
    })),
    freshness: { historian_lag_s: f.freshness.historian_lag_s, served_at: iso(0) },
    origin: "fixture",
  };
}

/**
 * The console's one data dependency.
 *
 * It asks the read API first and falls back to the bundled fixture, so the
 * screens render with nothing else running. The fallback is reported to the
 * caller and shown on the page: a console that quietly displayed invented
 * numbers as though they were a plant's would be worse than useless.
 *
 * When the read API exists this keeps its shape; only `origin` stops being
 * "fixture".
 */
export function useOverview(
  token: string | null,
  onUnauthorised: () => void,
  pollMs = 2000,
): Snapshot {
  const [snapshot, setSnapshot] = useState<Snapshot>(materialise);

  useEffect(() => {
    let live = true;
    const load = async () => {
      const result = await send<Omit<Snapshot, "origin">>({ path: "/v1/overview", token });
      if (!live) return;
      if (result.ok) {
        setSnapshot({ ...result.data, origin: "api" });
        return;
      }
      // A token the API refuses is the one failure a person can fix, so it is
      // reported rather than absorbed into the fallback.
      if (shouldRaiseGate(result.failure)) onUnauthorised();
      // Re-stamp the fixture so ages advance rather than freeze, and keep
      // saying on the page where the numbers came from.
      setSnapshot(materialise());
    };
    void load();
    const timer = setInterval(() => void load(), pollMs);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [token, onUnauthorised, pollMs]);

  return snapshot;
}
