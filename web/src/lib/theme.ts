/** What a person picked. `system` is whatever their computer is set to. */
export type Choice = "light" | "dark" | "system";

export const CHOICES: [Choice, string][] = [
  ["light", "Light"],
  ["dark", "Dark"],
  ["system", "System"],
];

/** Kept in the browser, per person and computer. `index.html` reads it too,
 *  before the first paint, so a dark console does not flash white. */
export const STORED_AS = "theme";

export const choiceFrom = (stored: string | null): Choice =>
  stored === "light" || stored === "dark" ? stored : "system";

export const themeFor = (choice: Choice, systemIsDark: boolean): "light" | "dark" =>
  choice === "system" ? (systemIsDark ? "dark" : "light") : choice;
