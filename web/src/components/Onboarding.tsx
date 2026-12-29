import type { ReactNode } from "react";
import type { Progress } from "../lib/onboarding";
import { Icon } from "./Icon";

/** Getting data in, from top to bottom in the order it is done. */
export function Onboarding({ children }: { children: ReactNode }) {
  return <main className="page onboard">{children}</main>;
}

export function OnboardingStep({
  number,
  title,
  about,
  progress,
  children,
}: {
  number: number;
  title: string;
  about: string;
  progress: Progress;
  children?: ReactNode;
}) {
  return (
    <section className={`onboard__step is-${progress}`} aria-labelledby={`step-${number}`}>
      <span className="onboard__number" aria-hidden="true">
        {progress === "done" ? <Icon name="check" size={22} /> : number}
      </span>
      <div className="onboard__what">
        <h2 id={`step-${number}`}>{title}</h2>
        <p className="page__hint">{about}</p>
      </div>
      {children ? <div className="onboard__body">{children}</div> : null}
    </section>
  );
}
