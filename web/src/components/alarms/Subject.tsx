import type { Alarm } from "../../lib/alarms";

/** What an alarm is about, and the way there. */
export function Subject({ alarm: a, onTag, onDevice }: { alarm: Alarm; onTag: (path: string) => void; onDevice: (id: number) => void }) {
  if (a.about === "tag") {
    return <div className="lines__detail"><button type="button" className="link link--quiet" onClick={() => onTag(a.subject)}><code>{a.subject}</code></button></div>;
  }
  const id = a.device_id;
  if (id === null) return null;
  return <div className="lines__detail"><button type="button" className="link link--quiet" onClick={() => onDevice(id)}>Look at the device</button></div>;
}
