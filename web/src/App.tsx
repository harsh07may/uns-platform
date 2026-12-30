import { useMemo, useState } from "react";
import { useAlarms } from "./data/useAlarms";
import { useConnections } from "./data/useConnections";
import { deviceOf } from "./data/useDevice";
import { useIntegrations } from "./data/useIntegrations";
import { useLines } from "./data/useLines";
import { useModelEditor } from "./data/useModelEditor";
import { useOverview, type Snapshot } from "./data/useOverview";
import { useRoute } from "./data/useRoute";
import { can } from "./data/session";
import { LiveData } from "./components/live/LiveData";
import { Admin } from "./components/admin/Admin";
import { useSession, type Session } from "./data/useSession";
import { attention as alarming } from "./lib/alarms";
import { causes, sourcesOf } from "./lib/cause";
import { statusWord } from "./lib/connection";
import { troubled } from "./lib/integration";
import { brought, opened, type View } from "./lib/live";
import { pathOf, type Page, type Route } from "./lib/route";
import { when } from "./lib/when";
import { branchToShow, buildTree, leavesUnder, nodeAt } from "./lib/tree";
import { Alarms } from "./components/alarms/Alarms";
import { TagAlarms } from "./components/alarms/TagAlarms";
import { ConnectionList } from "./components/connections/ConnectionList";
import { ConnectionPage } from "./components/connections/ConnectionPage";
import { NewConnection } from "./components/connections/NewConnection";
import { Crumbs } from "./components/Crumbs";
import { Header } from "./components/Header";
import { Sending } from "./components/integrations/Sending";
import { Lines } from "./components/Lines";
import { Namespace } from "./components/Namespace";
import { Schedule } from "./components/Schedule";
import { Sources } from "./components/Sources";
import { TagDetail } from "./components/TagDetail";
import { ChangePassword } from "./components/ChangePassword";
import { Sidebar, type Destination } from "./components/Sidebar";
import { SignIn } from "./components/SignIn";
import { Setup } from "./components/Setup";

const TITLES: Record<Page, string> = {
  devices: "Devices",
  lines: "Lines",
  integrations: "Integrations",
  monitor: "Data Catalog",
  live: "Live Data",
  alarms: "Alarms",
  admin: "Admin",
};

export default function App() {
  const session = useSession();
  if (session.state === "loading") return <p className="lines__empty">Reading…</p>;
  if (session.state === "setup") return <Setup onSetup={session.setup} />;
  if (session.state === "signed-out") return <SignIn onSignIn={session.signIn} />;
  return <SignedIn session={session} />;
}

/** Waits for the first answer. Until it is there, nothing on the page would be
 *  about this plant. */
function SignedIn({ session }: { session: Session }) {
  const snapshot = useOverview(session.lost);
  if (snapshot === null) return <p className="lines__empty">Reading…</p>;
  return <Console session={session} snapshot={snapshot} />;
}

function Console({ session, snapshot }: { session: Session; snapshot: Snapshot }) {
  // One place holds the session, and every data hook is handed its `lost`.
  // A hook that decided for itself what a 401 means would be a second place
  // to get it wrong.
  const lost = session.lost;
  const [route, go] = useRoute();
  const tab = route.page;
  const [changing, setChanging] = useState(false);
  const lines = useLines(lost);
  const models = useModelEditor(lost, (lines.view?.rows ?? []).flatMap((r) => r.revisions.map((v) => v.revision)));
  const connections = useConnections(lost);
  const devices = connections.list ?? [];
  const integrations = useIntegrations(lost);
  const alarms = useAlarms(lost);
  const device = useMemo(() => deviceOf(lost), [lost]);
  // In the order a plant is set up: a line is made from the signals of a
  // device, and its values are there to look at after that.
  const places: Route[] = [
    { page: "devices", at: "list" },
    { page: "lines" },
    { page: "integrations", at: "list" },
    { page: "monitor", path: "" },
    { page: "live" },
    { page: "alarms", section: "now" },
    ...(can(session.me, "user:admin") ? ([{ page: "admin", section: "people" }] as const) : []),
  ];
  const attention: Partial<Record<Page, number>> = {
    lines: lines.view?.attention,
    alarms: alarms.open ? alarming(alarms.open.alarms, alarms.open.watching) : 0,
    integrations: troubled(integrations.routes ?? []),
    devices: devices.filter((c) => statusWord(c.status.state)[0] === "bad").length,
  };
  const destinations: Destination<Page>[] = places.map((place) => ({
    id: place.page,
    label: TITLES[place.page],
    icon: place.page,
    href: pathOf(place),
    attention: attention[place.page] ?? 0,
  }));
  const tree = useMemo(() => buildTree(snapshot.readings), [snapshot.readings]);

  // What the address names, a folder or a tag: one choice, shown beside the
  // tree. Going back in the browser goes back through them.
  const browse = (path: string) => go({ page: "monitor", path });
  const selected = branchToShow(route.page === "monitor" && route.path !== "" ? route.path : null, snapshot.lines);

  // Up here so that it is still there after a look at another page.
  const roots = snapshot.lines.map((l) => l.root);
  const [shown, setShown] = useState<View | null>(null);
  const view = shown ?? opened(roots, snapshot.readings);

  const node = nodeAt(tree, selected);
  const readings = useMemo(() => leavesUnder(tree, selected), [tree, selected]);
  const tag = node?.reading ?? null;
  const model = snapshot.lines.find((m) => selected.startsWith(m.root));
  const down = causes(readings, devices);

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
        onGo={(page) => go(places.find((p) => p.page === page) ?? places[0])}
        me={session.me}
        onChangePassword={() => setChanging(true)}
        onSignOut={() => void session.signOut()}
      />

      {changing && session.me?.id !== undefined ? (
        <ChangePassword userId={session.me.id} onUnauthorised={lost} onClose={() => setChanging(false)} />
      ) : null}

      <div className="view">
      <Header title={TITLES[tab]} connections={devices} freshness={snapshot.freshness} />

      <div className="notices">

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

      </div>

      {tab === "lines" ? (
        <Lines
          view={lines.view}
          failure={lines.failure}
          editor={models}
          devices={devices}
          onRead={(id) => connections.get(id).then((r) => (r.ok ? r.data : null))}
          site={snapshot.site}
          onCatalog={() => browse("")}
          canWrite={can(session.me, "line:write")}
        />
      ) : null}

      {route.page === "devices" && route.at === "list" ? (
        <ConnectionList
          connections={connections}
          canWrite={can(session.me, "connection:write")}
          onAdd={() => go({ page: "devices", at: "new" })}
          onOpen={(id) => go({ page: "devices", at: id })}
        />
      ) : null}
      {route.page === "devices" && route.at === "new" ? (
        <NewConnection
          device={device}
          create={connections.create}
          onDone={(id) => go({ page: "devices", at: id })}
          onCancel={() => go({ page: "devices", at: "list" })}
        />
      ) : null}
      {route.page === "devices" && typeof route.at === "number" ? (
        <ConnectionPage
          key={route.at}
          id={route.at}
          connections={connections}
          alarms={alarms}
          canWrite={can(session.me, "connection:write")}
          onUnauthorised={lost}
          onGone={() => go({ page: "devices", at: "list" })}
        />
      ) : null}

      {route.page === "integrations" ? (
        <Sending
          route={route}
          go={go}
          integrations={integrations}
          site={snapshot.site}
          readings={snapshot.readings}
          canWrite={can(session.me, "connection:write")}
        />
      ) : null}

      {route.page === "admin" && session.me && can(session.me, "user:admin") ? (
        <Admin
          me={session.me}
          section={route.section}
          onGo={(section) => go({ page: "admin", section })}
          onUnauthorised={lost}
        />
      ) : null}

      {route.page === "alarms" ? (
        <Alarms
          section={route.section}
          go={go}
          alarms={alarms}
          integrations={integrations}
          site={snapshot.site}
          readings={snapshot.readings}
          devices={devices}
          may={{
            acknowledge: can(session.me, "alarm:acknowledge"),
            rules: can(session.me, "line:write"),
            notify: can(session.me, "connection:write"),
          }}
          onUnauthorised={lost}
        />
      ) : null}

      {route.page === "live" ? (
        <LiveData
          lines={roots}
          readings={snapshot.readings}
          view={view}
          onView={setShown}
          onOpen={browse}
          onUnauthorised={lost}
        />
      ) : null}

      {/* Rendered conditionally rather than hidden: `.shell` sets `display`,
          which beats the `hidden` attribute, so a hidden shell was drawn
          underneath the lines table. The tab's state lives up here, so
          unmounting it loses nothing. */}
      {tab === "monitor" ? (
        <div className="shell">
          <Namespace nodes={tree} selected={selected} onSelect={browse} />

          <main className="main">
            <div className="head">
              <Crumbs path={selected} onOpen={browse} />
              {tag ? null : <div className="facts">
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
              </div>}
            </div>

            {down.map(({ connection: c, tags }) => (
              <p className="notice" key={c.id}>
                <span className="notice__bar" aria-hidden="true" />
                <span>
                  <b>{c.name}</b> is {statusWord(c.status.state)[1].toLowerCase()}
                  {c.status.since ? <> since {when(c.status.since)}</> : null}, and{" "}
                  {tags === 1 ? "one tag here comes" : `${tags} tags here come`} from it.{" "}
                  <button type="button" className="link" onClick={() => go({ page: "devices", at: c.id })}>
                    Look at it
                  </button>
                </span>
              </p>
            ))}

            {tag ? (
              <>
              <TagDetail
                key={tag.path}
                reading={tag}
                onLive={() => {
                  setShown(brought(view, roots, tag.path));
                  go({ page: "live" });
                }}
                onUnauthorised={lost}
              />
              <TagAlarms reading={tag} readings={snapshot.readings} alarms={alarms} canWrite={can(session.me, "line:write")} />
              </>
            ) : (
              <Schedule readings={readings} root={selected} onSelect={browse} />
            )}

            <Sources single={tag !== null} sources={sourcesOf(readings, devices)} onOpen={(id) => go({ page: "devices", at: id })} />
          </main>
        </div>
      ) : null}
      </div>
    </div>
  );
}