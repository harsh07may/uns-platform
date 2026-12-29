/** How far along getting data in is. */
export type Progress = "done" | "now" | "later";

/**
 * Devices come first, because a line is made from their signals, and the
 * values are there to look at once there is a line. `null` is a count that is
 * not known yet: it marks nothing as done, and nothing as next.
 */
export function progress(devices: number | null, lines: number | null): Record<"devices" | "lines" | "data", Progress> {
  // A line without a device can be there: its device was deleted.
  const lined = (lines ?? 0) > 0;
  return {
    devices: devices === null ? "later" : devices === 0 ? "now" : "done",
    lines: lined ? "done" : devices !== null && devices > 0 && lines === 0 ? "now" : "later",
    data: lined ? "now" : "later",
  };
}
