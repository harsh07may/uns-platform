/** What the console checks and says about a backup, where it is tested. */

export const MIN_PASSPHRASE = 12;

/** Why the two boxes cannot be sent yet; `null` when they can. */
export function passphraseProblem(one: string, again: string): string | null {
  if (one.length < MIN_PASSPHRASE) return `At least ${MIN_PASSPHRASE} characters.`;
  if (one !== again) return "The two passphrases differ.";
  return null;
}

export function fileName(madeAt: string): string {
  return `backup-${madeAt.slice(0, 10)}.unsbackup`;
}

/** A file somebody chose, or a sentence about why it cannot be a backup. */
export function backupOf(text: string): { backup: unknown } | { error: string } {
  try {
    const backup = JSON.parse(text) as { uns_backup?: unknown };
    if (typeof backup?.uns_backup === "number") return { backup };
  } catch {
    // Cut short, or some other file: the same sentence.
  }
  return { error: "This is not a complete backup of this platform." };
}

/** What a restore brought back, and what it leaves to do. */
export function restoredOf(body: unknown): { words: string; todo: string[] } | null {
  const reply = body as { restored?: Record<string, number>; todo?: string[] } | null;
  const r = reply?.restored;
  if (!r) return null;
  const many = (n: number, one: string, more: string) => `${n} ${n === 1 ? one : more}`;
  return {
    words: [
      many(r.people ?? 0, "person", "people"),
      many(r.devices ?? 0, "device", "devices"),
      many(r.destinations ?? 0, "destination", "destinations"),
      many(r.alarm_rules ?? 0, "alarm rule", "alarm rules"),
    ].join(", "),
    todo: reply?.todo ?? [],
  };
}
