/** A stored time as the reader's own clock would show it. The exact one, with
 *  its microseconds and offset, belongs in a title beside it. */
export function when(iso: string | null | undefined): string {
  if (!iso) return "never";
  const at = new Date(iso);
  return Number.isNaN(at.getTime()) ? iso : at.toLocaleString();
}
