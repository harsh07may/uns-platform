import type { Me } from "../data/session";
import { useTheme } from "../data/useTheme";
import { CHOICES } from "../lib/theme";
import { Icon, type IconName } from "./Icon";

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
  const [theme, setTheme] = useTheme();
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

      <div className="side__account">
        <div className="side__theme" role="group" aria-label="Theme">
          {CHOICES.map(([choice, label]) => (
            <button key={choice} type="button" aria-pressed={choice === theme} onClick={() => setTheme(choice)}>
              {label}
            </button>
          ))}
        </div>
        <div className="side__who">
          Signed in as <b>{me?.name}</b> ({me?.role})
        </div>
        {me?.id !== undefined ? (
          <button type="button" className="side__action" onClick={onChangePassword}>
            Change password
          </button>
        ) : null}
        <button type="button" className="side__action" onClick={onSignOut}>
          Sign out
        </button>
      </div>
    </aside>
  );
}
