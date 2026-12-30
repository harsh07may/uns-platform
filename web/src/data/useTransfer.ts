import { useState } from "react";
import { asNew, checkedOf, chosenAtFirst, fileOf, type Checked } from "../lib/bundle";
import { lines, send, shouldRaiseGate } from "./client";

/** A file on its way in: what was chosen from it, and what came of it. */
export function useTransfer(onUnauthorised: () => void) {
  const [file, setFile] = useState<unknown>(null);
  const [checked, setChecked] = useState<Checked | null>(null);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [problems, setProblems] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);

  const ask = async (path: string, body: unknown): Promise<Checked | null> => {
    setBusy(true);
    const r = await send<unknown>({ method: "POST", path, body });
    setBusy(false);
    if (!r.ok) {
      if (shouldRaiseGate(r.failure)) onUnauthorised();
      setProblems(lines(r.failure));
      return null;
    }
    const read = checkedOf(r.data);
    setProblems(read ? [] : ["The answer could not be read."]);
    return read;
  };

  return {
    checked,
    chosen,
    problems,
    busy,
    open: async (text: string) => {
      setChecked(null);
      setProblems([]);
      const read = fileOf(text);
      if ("error" in read) return setProblems([read.error]);
      setFile(read.file);
      const next = await ask("/v1/bundle:check", read.file);
      setChecked(next);
      if (next) setChosen(chosenAtFirst(next.items));
    },
    tick: (id: string, on: boolean) =>
      setChosen((now) => {
        const next = new Set(now);
        if (on) next.add(id);
        else next.delete(id);
        return next;
      }),
    bringIn: async () => {
      const done = await ask("/v1/bundle:import", {
        bundle: file,
        chosen: [...chosen],
        as_new: asNew(checked?.items ?? [], chosen),
      });
      if (done) setChecked(done);
    },
  };
}
