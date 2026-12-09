// The gate that holds the Rust response and these TypeScript types together.
//
// `api.ts` is hand-written — no generator in this repository can express the
// discriminated union the source variants need, for the reason `CLAUDE.md`
// records — so nothing automatic keeps it in step with `control::api`. This
// file is that gate: `wire-sample.generated.json` is written by the Rust test
// `engine/crates/control/tests/shapes.rs`, from the service's own `assemble`,
// and the field names are compared here at compile time.
//
// Nothing here runs. `npm run build` fails, naming the offending field, when
// the API grows, loses or renames one.
//
// **Why names and not whole types.** Importing JSON widens its literals:
// `"good"` arrives as `string`, not as `Quality`. Assigning the sample
// straight to `Overview` therefore fails on every union-typed field even when
// nothing has drifted, which is a gate that cries wolf until someone casts it
// away — and `as unknown as` is exactly how the first version of this file
// managed to pass a deliberately renamed field. Names are what actually drift
// between a Rust struct and a hand-written interface, so names are what this
// checks, precisely and in both directions.

import sample from "../data/wire-sample.generated.json";
import type {
  Freshness,
  GatewaySummary,
  ModelSummary,
  Overview,
  Reading,
  SourceSummary,
} from "./api";

type Sample = typeof sample;

/**
 * Fails to compile unless `T` is `never`.
 *
 * The obvious spelling of this gate — `const missing: Missing<A, B>[] = []` —
 * does nothing at all, because an empty array is assignable to *every* array
 * type. That version shipped, passed, and was caught only by mutation
 * testing: adding a field the console had never declared built cleanly. A
 * constraint is the thing that actually fails, and it fails naming the field.
 */
type MustBeNever<T extends never> = T;

/** Keys the console's type declares that the API does not send. */
type Missing<Declared, Served> = Exclude<keyof Declared, keyof Served>;
/** Keys the API sends that the console's type has never heard of. */
type Stray<Declared, Served> = Exclude<keyof Served, keyof Declared>;

type ServedGateway = Sample["gateways"][number];
type ServedSource = ServedGateway["sources"][number];
type ServedReading = Sample["readings"][number];
type ServedModel = Sample["models"][number];
type ServedFreshness = Sample["freshness"];

// Two lines per shape, one per direction. A drifted field name makes one of
// these a non-`never` union, and `MustBeNever` refuses it by name.
export type OverviewMissing = MustBeNever<Missing<Overview, Sample>>;
export type OverviewStray = MustBeNever<Stray<Overview, Sample>>;

export type GatewayMissing = MustBeNever<Missing<GatewaySummary, ServedGateway>>;
export type GatewayStray = MustBeNever<Stray<GatewaySummary, ServedGateway>>;

export type SourceMissing = MustBeNever<Missing<SourceSummary, ServedSource>>;
export type SourceStray = MustBeNever<Stray<SourceSummary, ServedSource>>;

export type ReadingMissing = MustBeNever<Missing<Reading, ServedReading>>;
export type ReadingStray = MustBeNever<Stray<Reading, ServedReading>>;

export type ModelMissing = MustBeNever<Missing<ModelSummary, ServedModel>>;
export type ModelStray = MustBeNever<Stray<ModelSummary, ServedModel>>;

export type FreshnessMissing = MustBeNever<Missing<Freshness, ServedFreshness>>;
export type FreshnessStray = MustBeNever<Stray<Freshness, ServedFreshness>>;

// The fields whose *types* matter and survive JSON widening intact, checked
// where names alone would not notice a number becoming a string.
export const ages: number[] = sample.readings.map((r) => r.age_s);
export const lag: number = sample.freshness.historian_lag_s;
export const mismatchDetail: string[] = sample.gateways[0].mismatch_detail;
export const revisions: (number | null)[] = sample.gateways.map((g) => g.desired_revision);
