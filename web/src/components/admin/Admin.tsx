import { useState } from "react";
import { can, type Me } from "../../data/session";
import { Audit } from "./Audit";
import { Tokens } from "./Tokens";
import { Users } from "./Users";

type Section = "people" | "tokens" | "audit";

const TITLES: Record<Section, string> = {
  people: "People",
  tokens: "API tokens",
  audit: "Audit trail",
};

/** Who can get in, what can get in, and what they did: a tab each. */
export function Admin({ me, onUnauthorised }: { me: Me; onUnauthorised: () => void }) {
  const [section, setSection] = useState<Section>("people");
  const sections: Section[] = [
    "people",
    ...(can(me, "token:admin") ? (["tokens"] as const) : []),
    ...(can(me, "audit:read") ? (["audit"] as const) : []),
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
            onClick={() => setSection(s)}
          >
            {TITLES[s]}
          </button>
        ))}
      </nav>

      {/* Hidden rather than unmounted. A new token's secret is shown once and
          held only by this screen, so leaving the tab to check something must
          not throw it away; nor should a half-filled form be. */}
      <div hidden={section !== "people"}>
        <Users me={me} onUnauthorised={onUnauthorised} />
      </div>
      {sections.includes("tokens") ? (
        <div hidden={section !== "tokens"}>
          <Tokens onUnauthorised={onUnauthorised} />
        </div>
      ) : null}

      {/* Mounted when opened, so it includes what was just done next door. */}
      {section === "audit" ? <Audit onUnauthorised={onUnauthorised} /> : null}
    </main>
  );
}
