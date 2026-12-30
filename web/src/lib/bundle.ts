/**
 * What the console makes of `/v1/bundle:check` and `:import`.
 *
 * A reply that is not read right renders as an empty list, which says "nothing
 * to do" about a file that was refused. So it is read here, where it is tested.
 */

export type Status = "new" | "different" | "same" | "refused";

export interface Item {
  id: string;
  part: string;
  name: string;
  status: Status;
  /** Of a different one: what differs. */
  fields: string[];
  /** Of a refused one: why. */
  why: string[];
  /** What is left to do by hand once it is here. */
  todo: string[];
  /** What bringing it in does to what runs now. */
  warns: string[];
}

export interface Checked {
  items: Item[];
  /** Only after an import: the ids that were brought in. */
  imported: string[] | null;
}

export const PARTS = [
  { part: "connection", title: "Devices" },
  { part: "line", title: "Lines" },
  { part: "destination", title: "Destinations" },
  { part: "route", title: "Routes" },
  { part: "code_table", title: "Lists of codes" },
  { part: "alarm_rule", title: "Alarm rules" },
] as const;

/** `null` when the reply is not one of these. */
export function checkedOf(body: unknown): Checked | null {
  const reply = body as { items?: unknown; imported?: unknown } | null;
  if (!Array.isArray(reply?.items)) return null;
  return {
    items: reply.items as Item[],
    imported: Array.isArray(reply.imported) ? (reply.imported as string[]) : null,
  };
}

/** A file somebody chose, or a sentence about why it cannot be one of ours. */
export function fileOf(text: string): { file: unknown } | { error: string } {
  try {
    const file = JSON.parse(text) as { format?: unknown };
    if (typeof file?.format === "number") return { file };
  } catch {
    // The same sentence: either way it is the wrong file.
  }
  return { error: "This is not a file that was exported from this platform." };
}

export function choosable(item: Item): boolean {
  return item.status === "new" || item.status === "different";
}

/** What is ticked when the list appears: what is new. Replacing what is here is
 *  ticked by the person who means to. */
export function chosenAtFirst(items: Item[]): Set<string> {
  return new Set(items.filter((i) => i.status === "new").map((i) => i.id));
}

export function groupsOf(items: Item[]): { title: string; items: Item[] }[] {
  return PARTS.map(({ part, title }) => ({ title, items: items.filter((i) => i.part === part) })).filter(
    (g) => g.items.length > 0,
  );
}

export function words(item: Item): string {
  switch (item.status) {
    case "new":
      return "New";
    case "different":
      return `Differs: ${item.fields.map((f) => f.replaceAll("_", " ")).join(", ")}`;
    case "same":
      return "Already here";
    case "refused":
      return item.why.join("; ");
  }
}

/** What a person should know before ticking it, and not only afterwards. */
export function notes(item: Item): string[] {
  return choosable(item) ? [...(item.warns ?? []), ...item.todo] : [];
}

/** Of what is chosen, what is new here. The server refuses one that somebody
 *  has added since, instead of writing over it. */
export function asNew(items: Item[], chosen: Set<string>): string[] {
  return items.filter((i) => i.status === "new" && chosen.has(i.id)).map((i) => i.id);
}

/** What an import did, and what it leaves to a person. Of what was not chosen
 *  nothing is left to do, and only what was chosen can have failed. */
export function outcome(checked: Checked, chosen: Set<string>): { brought: number; todo: string[]; failed: Item[] } {
  const imported = new Set(checked.imported ?? []);
  return {
    brought: imported.size,
    todo: checked.items.filter((i) => imported.has(i.id)).flatMap((i) => i.todo),
    failed: checked.items.filter((i) => i.status === "refused" && chosen.has(i.id)),
  };
}
