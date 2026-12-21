import { useMemo, useState } from "react";
import { useConfigEditor } from "./data/useConfigEditor";
import { useDiscovery } from "./data/useDiscovery";
import { useGateways } from "./data/useGateways";
import { useGatewayConfigs } from "./data/useGatewayConfigs";
import { useLines } from "./data/useLines";
import { useModelEditor } from "./data/useModelEditor";
import { useOverview } from "./data/useOverview";
import { can } from "./data/session";
import { Users } from "./components/admin/Users";
import { Tokens } from "./components/admin/Tokens";
import { Audit } from "./components/admin/Audit";
import { useSession, type Session } from "./data/useSession";
import { buildTree, leavesUnder, nodeAt } from "./lib/tree";
import { Gateways } from "./components/Gateways";
import { Lines } from "./components/Lines";
import { Namespace } from "./components/Namespace";
import { PanelStrip } from "./components/PanelStrip";
import { Schedule } from "./components/Schedule";
import { Sources } from "./components/Sources";
import { TagDetail } from "./components/TagDetail";
import { ChangePassword } from "./components/ChangePassword";
import { SignIn } from "./components/SignIn";
import { Setup } from "./components/Setup";

/** The three things the console shows. Gateways is the only one that writes. */
type Tab = "tree" | "lines" | "gateways" | "admin";

/** Labelled "Namespace tree" rather than "Namespace", which is the mark in
 *  the header strip: one word meaning two things on one screen. */
const TABS: [Tab, string][] = [
  ["tree", "Namespace tree"],
  ["lines", "Lines"],
  ["gateways", "Gateways"],
];

export default function App() {
  const session = useSession();
  if (session.state === "loading") return <p className="lines__empty">Reading…</p>;
  if (session.state === "setup") return <Setup onSetup={session.setup} />;
  if (session.state === "signed-out") return <SignIn onSignIn={session.signIn} />;
  return <Console session={session} />;
}

function Console({ session }: { session: Session }) {
  // One place holds the session, and every data hook is handed its `lost`.
  // A hook that decided for itself what a 401 means would be a second place
  // to get it wrong.
  const lost = session.lost;
  const [tab, setTab] = useState<Tab>("tree");
  const [changing, setChanging] = useState(false);
  const snapshot = useOverview(lost);
  const lines = useLines(lost);
  const gateways = useGateways(lost);
  const editor = useConfigEditor(lost);
  const discovery = useDiscovery(lost);
  const models = useModelEditor(lost);
  const gatewayConfigs = useGatewayConfigs(lost);
  const tabs: [Tab, string][] = can(session.me, "user:admin")
    ? [...TABS, ["admin", "Admin"]]
    : TABS;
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

      <p className="gate gate--held">
        <span className="gate__bar" aria-hidden="true" />
        <span className="gate__text">
          Signed in as <b>{session.me?.name}</b> ({session.me?.role})
        </span>
        {session.me?.id !== undefined ? (
          <button className="gate__forget" type="button" onClick={() => setChanging((c) => !c)}>
            Change password
          </button>
        ) : null}
        <button className="gate__forget" type="button" onClick={() => void session.signOut()}>
          Sign out
        </button>
      </p>

      {changing && session.me?.id !== undefined ? (
        <ChangePassword userId={session.me.id} onUnauthorised={lost} onDone={() => setChanging(false)} />
      ) : null}

      <nav className="tabs">
        {tabs.map(([id, label]) => (
          <button
            key={id}
            type="button"
            className={tab === id ? "tabs__tab tabs__tab--on" : "tabs__tab"}
            aria-current={tab === id}
            onClick={() => setTab(id)}
          >
            {label}
            {/* The count is on the tab because the reason to open it is that
                something disagrees, and nobody opens a tab to find out that
                nothing is wrong. */}
            {id === "lines" && lines.view && lines.view.attention > 0 ? (
              <span className="tabs__count">{lines.view.attention}</span>
            ) : null}
            {id === "gateways" && gateways.view && gateways.view.attention > 0 ? (
              <span className="tabs__count">{gateways.view.attention}</span>
            ) : null}
          </button>
        ))}
      </nav>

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

      {/* Not on the Gateways tab: that tab says the same thing per gateway,
          with the revision it was asked for beside the one it reports, and
          two copies of one sentence read as two problems. */}
      {(tab === "gateways" ? [] : mismatched).map((g) => (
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

      {tab === "lines" ? (
        <Lines
          view={lines.view}
          failure={lines.failure}
          editor={models}
          configs={gatewayConfigs.configs}
          onNeedConfig={gatewayConfigs.need}
          gateways={(gateways.view?.rows ?? []).map((r) => r.gateway_id)}
          canWrite={can(session.me, "model:write")}
        />
      ) : null}

      {tab === "gateways" ? (
        <Gateways
          view={gateways.view}
          failure={gateways.failure}
          editor={editor}
          discovery={discovery}
          canWrite={can(session.me, "connection:write")}
        />
      ) : null}

      {tab === "admin" && session.me && can(session.me, "user:admin") ? (
        <>
          <Users me={session.me} onUnauthorised={lost} />
          {can(session.me, "token:admin") ? <Tokens onUnauthorised={lost} /> : null}
          {can(session.me, "audit:read") ? <Audit onUnauthorised={lost} /> : null}
        </>
      ) : null}

      {/* Rendered conditionally rather than hidden: `.shell` sets `display`,
          which beats the `hidden` attribute, so a hidden shell was drawn
          underneath the lines table. The tab's state lives up here, so
          unmounting it loses nothing. */}
      {tab === "tree" ? (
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

            {open ? (
              <TagDetail reading={open} onClose={() => setOpenTag(null)} onUnauthorised={lost} />
            ) : null}

            <Sources gateways={snapshot.gateways} />
          </main>
        </div>
      ) : null}
    </>
  );
}