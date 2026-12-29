import type { Me } from "../data/session";
import { Icon, type IconName } from "./Icon";
import { Profile } from "./Profile";

export interface Destination<Id extends string> {
  id: Id;
  label: string;
  icon: IconName;
  href: string;
  /** How many things there want looking at. The reason to open a page is that
   *  something disagrees, so the count is on the way in. */
  attention: number;
}

/** Where you are, where you can go, and who you are signed in as. */
export function Sidebar<Id extends string>({
  site,
  destinations,
  current,
  onGo,
  me,
  onChangePassword,
  onSignOut,
}: {
  site: string;
  destinations: Destination<Id>[];
  current: Id;
  onGo: (id: Id) => void;
  me: Me | null;
  onChangePassword: () => void;
  onSignOut: () => void;
}) {
  return (
    <aside className="side">
      <div className="side__brand">
        <span className="side__mark">Namespace</span>
        <span className="side__site">{site}</span>
      </div>

      <nav className="side__nav" aria-label="Pages">
        {destinations.map((d) => (
          <a
            key={d.id}
            href={d.href}
            className="side__link"
            aria-current={d.id === current ? "page" : undefined}
            onClick={(e) => {
              // With a key held it is the browser's: a new tab, a new window.
              if (e.ctrlKey || e.metaKey || e.shiftKey) return;
              e.preventDefault();
              onGo(d.id);
            }}
          >
            <Icon name={d.icon} />
            <span className="side__label">{d.label}</span>
            {d.attention > 0 ? (
              <span className="side__count" title={`${d.attention} to look at`}>
                {d.attention}
              </span>
            ) : null}
          </a>
        ))}
      </nav>

      <Profile me={me} onChangePassword={onChangePassword} onSignOut={onSignOut} />
    </aside>
  );
}
