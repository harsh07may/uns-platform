import { useRef, useState } from "react";
import type { Me } from "../data/session";
import { useTheme } from "../data/useTheme";
import { initials } from "../lib/initials";
import { CHOICES } from "../lib/theme";
import { Icon } from "./Icon";
import { useDismiss } from "./useDismiss";

/** Who is signed in, and what they can change about that. */
export function Profile({
  me,
  onChangePassword,
  onSignOut,
}: {
  me: Me | null;
  onChangePassword: () => void;
  onSignOut: () => void;
}) {
  const [theme, setTheme] = useTheme();
  const [open, setOpen] = useState(false);
  const whole = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const name = me?.name ?? "";

  useDismiss(whole, open, (escaped) => {
    setOpen(false);
    if (escaped) button.current?.focus();
  });

  return (
    <div className="profile" ref={whole}>
      {open ? (
        <div className="profile__menu" id="profile-menu">
          <p className="profile__who">
            <b>{name}</b>
            {me?.email ? <span>{me.email}</span> : null}
          </p>
          <div className="profile__theme" role="group" aria-label="Theme">
            {CHOICES.map(([choice, label]) => (
              <button key={choice} type="button" aria-pressed={choice === theme} onClick={() => setTheme(choice)}>
                {label}
              </button>
            ))}
          </div>
          {me?.id !== undefined ? (
            <button
              type="button"
              className="profile__action"
              onClick={() => {
                setOpen(false);
                onChangePassword();
              }}
            >
              Change password
            </button>
          ) : null}
          <button type="button" className="profile__action" onClick={onSignOut}>
            Sign out
          </button>
        </div>
      ) : null}
      <button
        ref={button}
        type="button"
        className="profile__button"
        aria-label={`Your account, ${name}`}
        aria-expanded={open}
        aria-controls="profile-menu"
        onClick={() => setOpen(!open)}
      >
        <span className="profile__photo" aria-hidden="true">{initials(name)}</span>
        <span className="profile__name">
          <b>{name}</b>
          <span>{me?.role}</span>
        </span>
        <Icon name="chevron" />
      </button>
    </div>
  );
}
