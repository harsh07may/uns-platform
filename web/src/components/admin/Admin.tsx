import { can, type Me } from "../../data/session";
import type { AdminSection as Section } from "../../lib/route";
import { Api } from "./Api";
import { Audit } from "./Audit";
import { Backup } from "./Backup";
import { Runtimes } from "./Runtimes";
import { Storage } from "./Storage";
import { Tokens } from "./Tokens";
import { Transfer } from "./Transfer";
import { Users } from "./Users";

const TITLES: Record<Section, string> = {
  people: "People",
  tokens: "API tokens",
  runtimes: "Runtimes",
  storage: "Storage",
  transfer: "Export and import",
  backup: "Backup",
  audit: "Audit trail",
  api: "API",
};

/** Who can get in, what can get in, and what they did: a tab each. */
export function Admin({
  me,
  section,
  onGo,
  onUnauthorised,
}: {
  me: Me;
  section: Section;
  onGo: (section: Section) => void;
  onUnauthorised: () => void;
}) {
  const sections: Section[] = [
    "people",
    ...(can(me, "token:admin") ? (["tokens"] as const) : []),
    "runtimes",
    ...(can(me, "storage:write") ? (["storage"] as const) : []),
    ...(can(me, "connection:write") ? (["transfer"] as const) : []),
    ...(can(me, "backup:admin") ? (["backup"] as const) : []),
    ...(can(me, "audit:read") ? (["audit"] as const) : []),
    "api",
  ];

  return (
    <main className="page">
      <nav className="tabs" aria-label="Admin">
        {sections.map((s) => (
          <button
            key={s}
            type="button"
            className="tabs__tab"
            aria-current={s === section ? "page" : undefined}
            onClick={() => onGo(s)}
          >
            {TITLES[s]}
          </button>
        ))}
      </nav>

      {/* Hidden rather than unmounted. A new token's secret is shown once and
          held only by this screen, so leaving the tab to check something must
          not throw it away. */}
      <div hidden={section !== "people"}>
        <Users me={me} onUnauthorised={onUnauthorised} />
      </div>
      {sections.includes("tokens") ? (
        <div hidden={section !== "tokens"}>
          <Tokens onUnauthorised={onUnauthorised} />
        </div>
      ) : null}

      {section === "runtimes" ? <Runtimes onUnauthorised={onUnauthorised} /> : null}

      {section === "storage" ? <Storage onUnauthorised={onUnauthorised} /> : null}

      {/* Kept, like the tokens: a list half chosen is not to be lost. */}
      {sections.includes("transfer") ? (
        <div hidden={section !== "transfer"}>
          <Transfer onUnauthorised={onUnauthorised} />
        </div>
      ) : null}

      {section === "backup" ? <Backup onUnauthorised={onUnauthorised} /> : null}

      {section === "api" ? <Api onUnauthorised={onUnauthorised} /> : null}

      {/* Mounted when opened, so it includes what was just done next door. */}
      {section === "audit" ? <Audit onUnauthorised={onUnauthorised} /> : null}
    </main>
  );
}
