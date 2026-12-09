import { useMemo, useState } from "react";
import { useOverview } from "./data/useOverview";
import { buildTree, leavesUnder, nodeAt } from "./lib/tree";
import { Namespace } from "./components/Namespace";
import { PanelStrip } from "./components/PanelStrip";
import { Schedule } from "./components/Schedule";
import { Sources } from "./components/Sources";
import { TagDetail } from "./components/TagDetail";

export default function App() {
  const snapshot = useOverview();
  const tree = useMemo(() => buildTree(snapshot.readings), [snapshot.readings]);

  // Open on the first line with tags under it, so the console shows data on
  // load instead of an explanation of how to find data.
  const firstModelRoot = snapshot.models[0]?.root ?? "";
  const [selected, setSelected] = useState(firstModelRoot);

  // Which tag's history is open. Held as a path rather than as the reading
  // itself, so the panel follows the live value on every poll instead of
  // freezing on whatever the row said when it was clicked.
  const [openTag, setOpenTag] = useState<string | null>(null);
  const open = snapshot.readings.find((r) => r.path === openTag) ?? null;

  const node = nodeAt(tree, selected);
  const readings = useMemo(() => leavesUnder(tree, selected), [tree, selected]);
  const model = snapshot.models.find((m) => selected.startsWith(m.root));
  const mismatched = snapshot.gateways.filter((g) => g.config_mismatch);

  const counts = readings.reduce(
    (acc, r) => ({ ...acc, [r.quality]: acc[r.quality] + 1 }),
    { good: 0, stale: 0, bad: 0 } as Record<string, number>,
  );

  return (
    <>
      <PanelStrip site={snapshot.site} gateways={snapshot.gateways} freshness={snapshot.freshness} />

      {snapshot.origin === "fixture" ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>Showing example data.</b> The read API is not answering on <code>/v1/overview</code>,
            so these are the tags from the repository's own rig and water-treatment models with
            stand-in values. Nothing here came from a plant.
          </span>
        </p>
      ) : null}

      {mismatched.map((g) => (
        <p className="notice" key={g.gateway_id}>
          <span className="notice__bar" aria-hidden="true" />
          <span>
            {/* The API says why, per gateway. A single hardcoded sentence here
                used to claim every mismatch was an unadopted revision, which
                is wrong for the case that matters most: a gateway reporting
                the right revision while not collecting a source in it. */}
            <b>{g.gateway_id}</b> does not match its configuration. The gateway keeps
            collecting on what it last applied.
            {g.mismatch_detail.map((d, i) => (
              <span className="notice__detail" key={i}>
                {d}
              </span>
            ))}
          </span>
        </p>
      ))}

      <div className="shell">
        <Namespace nodes={tree} selected={selected} onSelect={setSelected} />

        <main className="main">
          <div className="head">
            <div className="head__path">{selected || "—"}</div>
            <div className="head__facts">
              <span className="head__fact">
                <b>{readings.length}</b> tags
              </span>
              <span className="head__fact">
                <b>{counts.good}</b> good
              </span>
              {counts.stale > 0 ? (
                <span className="head__fact">
                  <b>{counts.stale}</b> stale
                </span>
              ) : null}
              {counts.bad > 0 ? (
                <span className="head__fact">
                  <b>{counts.bad}</b> bad
                </span>
              ) : null}
              {model ? (
                <span className="head__fact">
                  model <b>{model.revision}</b>
                </span>
              ) : null}
              {model ? (
                <span className="head__fact">
                  <b>{model.rule_count}</b> rules producing {model.events.join(", ")}
                </span>
              ) : null}
            </div>
          </div>

          <Schedule
            readings={readings}
            root={node?.path ?? selected}
            selected={openTag}
            onSelect={(path) => setOpenTag((cur) => (cur === path ? null : path))}
          />

          {open ? <TagDetail reading={open} onClose={() => setOpenTag(null)} /> : null}

          <Sources gateways={snapshot.gateways} />
        </main>
      </div>
    </>
  );
}
