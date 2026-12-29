import { useMemo, useState } from "react";
import { useConnections } from "./data/useConnections";
import { deviceOf } from "./data/useDevice";
import { useLines } from "./data/useLines";
import { useModelEditor } from "./data/useModelEditor";
import { useOverview, type Snapshot } from "./data/useOverview";
import { useRoute } from "./data/useRoute";
import { can } from "./data/session";
import { Admin } from "./components/admin/Admin";
import { useSession, type Session } from "./data/useSession";
import { causes, sourcesOf } from "./lib/cause";
import { statusWord } from "./lib/connection";
import { progress } from "./lib/onboarding";
import { pathOf, type Page, type Route } from "./lib/route";
import { when } from "./lib/when";
import { branchToShow, buildTree, leavesUnder, nodeAt } from "./lib/tree";
import { ConnectionList } from "./components/connections/ConnectionList";
import { ConnectionPage } from "./components/connections/ConnectionPage";
import { NewConnection } from "./components/connections/NewConnection";
import { Header } from "./components/Header";
import { Lines } from "./components/Lines";
import { Namespace } from "./components/Namespace";
import { Onboarding, OnboardingStep } from "./components/Onboarding";
import { Schedule } from "./components/Schedule";
import { Sources } from "./components/Sources";
import { TagDetail } from "./components/TagDetail";
import { ChangePassword } from "./components/ChangePassword";
import { Sidebar, type Destination } from "./components/Sidebar";
import { SignIn } from "./components/SignIn";
import { Setup } from "./components/Setup";

const TITLES: Record<Page, string> = {
  onboarding: "Onboarding",
  monitor: "Data Catalog",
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
  const device = useMemo(() => deviceOf(lost), [lost]);
  const places: Route[] = [
    { page: "onboarding", at: "steps" },
    { page: "monitor" },
    ...(can(session.me, "user:admin") ? ([{ page: "admin", section: "people" }] as const) : []),
  ];
  const attention: Partial<Record<Page, number>> = {
    onboarding: (lines.view?.attention ?? 0) + devices.filter((c) => statusWord(c.status.state)[0] === "bad").length,
  };
  const destinations: Destination<Page>[] = places.map((place) => ({
    id: place.page,
    label: TITLES[place.page],
    icon: place.page,
    href: pathOf(place),
    attention: attention[place.page] ?? 0,
  }));
  const steps = progress(connections.list?.length ?? null, lines.view?.rows.length ?? null);
  const tree = useMemo(() => buildTree(snapshot.readings), [snapshot.readings]);

  const [picked, setPicked] = useState<string | null>(null);
  const selected = branchToShow(picked, snapshot.lines);

  // Which tag's history is open. Held as a path rather than as the reading
  // itself, so the panel follows the live value on every poll instead of
  // freezing on whatever the row said when it was clicked.
  const [openTag, setOpenTag] = useState<string | null>(null);
  const open = snapshot.readings.find((r) => r.path === openTag) ?? null;

  const node = nodeAt(tree, selected);
  const readings = useMemo(() => leavesUnder(tree, selected), [tree, selected]);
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
        onGo={(page) => go(places.find((p) => p.page === page) ?? { page: "monitor" })}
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

      {route.page === "onboarding" && route.at === "steps" ? (
        <Onboarding>
          {/* One thing at a time: a line being edited has the page to itself. */}
          {models.draft === null ? (
            <OnboardingStep
              number={1}
              title="Connect your devices"
              about="A PLC, a meter or an MQTT broker, and what to collect from it."
              progress={steps.devices}
            >
              <ConnectionList
                connections={connections}
                canWrite={can(session.me, "connection:write")}
                onAdd={() => go({ page: "onboarding", at: "new" })}
                onOpen={(id) => go({ page: "onboarding", at: id })}
              />
            </OnboardingStep>
          ) : null}
          <OnboardingStep
            number={2}
            title="Set up your lines"
            about="A line gives the signals names, units and a place people know."
            progress={steps.lines}
          >
            {/* What it says while it reads, or why it could not, still shows. */}
            {steps.lines === "later" && lines.view !== null ? null : (
              <Lines
                view={lines.view}
                failure={lines.failure}
                editor={models}
                devices={devices}
                onRead={(id) => connections.get(id).then((r) => (r.ok ? r.data : null))}
                site={snapshot.site}
                onCatalog={() => go({ page: "monitor" })}
                canWrite={can(session.me, "line:write")}
              />
            )}
          </OnboardingStep>
          {models.draft === null ? (
            <OnboardingStep
              number={3}
              title="See your data"
              about="The values of every running line, with their history, are in the Data Catalog."
              progress={steps.data}
            >
              {steps.data === "later" ? null : (
                <button type="button" className="form__cancel" onClick={() => go({ page: "monitor" })}>
                  Open the Data Catalog
                </button>
              )}
            </OnboardingStep>
          ) : null}
        </Onboarding>
      ) : null}
      {route.page === "onboarding" && route.at === "new" ? (
        <NewConnection
          device={device}
          create={connections.create}
          onDone={(id) => go({ page: "onboarding", at: id })}
          onCancel={() => go({ page: "onboarding", at: "steps" })}
        />
      ) : null}
      {route.page === "onboarding" && typeof route.at === "number" ? (
        <ConnectionPage
          key={route.at}
          id={route.at}
          connections={connections}
          canWrite={can(session.me, "connection:write")}
          onUnauthorised={lost}
          onGone={() => go({ page: "onboarding", at: "steps" })}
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

      {/* Rendered conditionally rather than hidden: `.shell` sets `display`,
          which beats the `hidden` attribute, so a hidden shell was drawn
          underneath the other pages. The tab's state lives up here, so
          unmounting it loses nothing. */}
      {tab === "monitor" ? (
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

            {down.map(({ connection: c, tags }) => (
              <p className="notice" key={c.id}>
                <span className="notice__bar" aria-hidden="true" />
                <span>
                  <b>{c.name}</b> is {statusWord(c.status.state)[1].toLowerCase()}
                  {c.status.since ? <> since {when(c.status.since)}</> : null}, and{" "}
                  {tags === 1 ? "one tag here comes" : `${tags} tags here come`} from it.{" "}
                  <button type="button" className="link" onClick={() => go({ page: "onboarding", at: c.id })}>
                    Look at it
                  </button>
                </span>
              </p>
            ))}

            <Schedule
              readings={readings}
              root={node?.path ?? selected}
              selected={openTag}
              onSelect={(path) => setOpenTag((cur) => (cur === path ? null : path))}
            />

            {open ? (
              <TagDetail reading={open} onClose={() => setOpenTag(null)} onUnauthorised={lost} />
            ) : null}

            <Sources sources={sourcesOf(readings, devices)} onOpen={(id) => go({ page: "onboarding", at: id })} />
          </main>
        </div>
      ) : null}
      </div>
    </div>
  );
}