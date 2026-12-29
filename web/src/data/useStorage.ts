import { useCallback, useEffect, useState } from "react";
import { lines, send, shouldRaiseGate, type Failure } from "./client";
import { readStorage, wouldDelete, type Storage } from "./storage";

/** Saved, or what to tell or ask the person. */
export type Saved = { saved: true } | { refused: string } | { deletes: string };

export function useStorage(onUnauthorised: () => void) {
  const [storage, setStorage] = useState<Storage | null>(null);
  const [error, setError] = useState<string | null>(null);

  const take = useCallback((body: unknown) => {
    const read = readStorage(body);
    if (read) setStorage(read);
    setError(read ? null : "the control API did not say how long readings are kept");
  }, []);

  const failed = useCallback(
    (failure: Failure) => {
      if (shouldRaiseGate(failure)) onUnauthorised();
      return lines(failure).join(" ");
    },
    [onUnauthorised],
  );

  useEffect(() => {
    let live = true;
    void send<unknown>({ path: "/v1/storage" }).then((r) => {
      if (!live) return;
      if (r.ok) take(r.data);
      else setError(failed(r.failure));
    });
    return () => {
      live = false;
    };
  }, [take, failed]);

  const save = async (keep_days: number | null, confirmed: boolean): Promise<Saved> => {
    const path = confirmed ? "/v1/storage?confirm=true" : "/v1/storage";
    const r = await send<unknown>({ method: "PUT", path, body: { keep_days } });
    if (r.ok) {
      take(r.data);
      return { saved: true };
    }
    const deletes = wouldDelete(r.failure.status, r.failure.body);
    return deletes ? { deletes } : { refused: failed(r.failure) };
  };

  return { storage, error, save };
}
