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
import { branchToShow, buildTree, leavesUnder, nodeAt } from "./lib/tree";
import { Gateways } from "./components/Gateways";
import { Header } from "./components/Header";
import { Lines } from "./components/Lines";
import { Namespace } from "./components/Namespace";
import { Schedule } from "./components/Schedule";
import { Sources } from "./components/Sources";
import { TagDetail } from "./components/TagDetail";
import { ChangePassword } from "./components/ChangePassword";
import { Sidebar, type Destination } from "./components/Sidebar";
import { SignIn } from "./components/SignIn";
import { Setup } from "./components/Setup";

/** The pages of the console. */
type Tab = "tree" | "lines" | "gateways" | "admin";

/** Labelled "Namespace tree" rather than "Namespace", which is the mark
 *  above it in the sidebar: one word meaning two things on one screen. */
const TITLES: Record<Tab, string> = {
  tree: "Namespace tree",
  lines: "Lines",
  gateways: "Gateways",
  admin: "Admin",
};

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
  const pages: Tab[] = can(session.me, "user:admin")
    ? ["tree", "lines", "gateways", "admin"]
    : ["tree", "lines", "gateways"];
  const attention: Partial<Record<Tab, number>> = {
    lines: lines.view?.attention,
    gateways: gateways.view?.attention,
  };
  const destinations: Destination<Tab>[] = pages.map((id) => ({
    id,
    label: TITLES[id],
    icon: id,
    attention: attention[id] ?? 0,
  }));
  const tree = useMemo(() => buildTree(snapshot.readings), [snapshot.readings]);

  const [picked, setPicked] = useState<string | null>(null);
  const selected = branchToShow(picked, snapshot.models);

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
    <div className="app">
      <Sidebar
        site={snapshot.site}
        destinations={destinations}
        current={tab}
        onGo={setTab}
        me={session.me}
        onChangePassword={() => setChanging((c) => !c)}
        onSignOut={() => void session.signOut()}
      />

      <div className="view">
      <Header title={TITLES[tab]} gateways={snapshot.gateways} freshness={snapshot.freshness} />

      <div className="notices">
      {changing && session.me?.id !== undefined ? (
        <ChangePassword userId={session.me.id} onUnauthorised={lost} onDone={() => setChanging(false)} />
      ) : null}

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
      </div>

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
        <main className="page">
          <Users me={session.me} onUnauthorised={lost} />
          {can(session.me, "token:admin") ? <Tokens onUnauthorised={lost} /> : null}
          {can(session.me, "audit:read") ? <Audit onUnauthorised={lost} /> : null}
        </main>
      ) : null}

      {/* Rendered conditionally rather than hidden: `.shell` sets `display`,
          which beats the `hidden` attribute, so a hidden shell was drawn
          underneath the lines table. The tab's state lives up here, so
          unmounting it loses nothing. */}
      {tab === "tree" ? (
        <div className="shell">
          <Namespace nodes={tree} selected={selected} onSelect={setPicked} />

          <main className="main">
            <div className="head">
              <h2 className="head__path">{selected || "—"}</h2>
              <div className="facts">
                <span className="fact">
                  <b>{readings.length}</b> tags
                </span>
                <span className="fact">
                  <b>{counts.good}</b> good
                </span>
                {counts.stale > 0 ? (
                  <span className="fact">
                    <b>{counts.stale}</b> stale
                  </span>
                ) : null}
                {counts.bad > 0 ? (
                  <span className="fact">
                    <b>{counts.bad}</b> bad
                  </span>
                ) : null}
                {model ? (
                  <span className="fact">
                    model <b>{model.revision}</b>
                  </span>
                ) : null}
                {model ? (
                  <span className="fact">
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
      </div>
    </div>
  );
}