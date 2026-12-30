import { useCallback, useEffect, useMemo, useState } from "react";
import type { Alarm, CodeTable, Rule, Watching } from "../lib/alarms";
import { lines, send, shouldRaiseGate, type Result } from "./client";

export interface Open {
  alarms: Alarm[];
  /** More than `alarms` holds, on a very bad day. */
  total: number;
  watching: Watching;
}

/** What went wrong, in sentences; none when it worked. */
type Said = Promise<string[]>;

export interface Alarms {
  /** `null` until the API has answered. */
  open: Open | null;
  rules: Rule[] | null;
  tables: CodeTable[] | null;
  error: string | null;
  acknowledge: (ids: number[], comment: string) => Said;
  saveRule: (body: object, id?: number) => Said;
  removeRule: (id: number) => Said;
  saveTable: (body: object, id?: number) => Said;
  removeTable: (id: number) => Said;
}

function useAsk(onUnauthorised: () => void) {
  return useCallback(
    async <T,>(method: "GET" | "POST" | "PUT" | "DELETE", path: string, body?: unknown): Promise<Result<T>> => {
      const r = await send<T>({ method, path, body });
      if (!r.ok && shouldRaiseGate(r.failure)) onUnauthorised();
      return r;
    },
    [onUnauthorised],
  );
}

/** What is wrong, asked again every few seconds, and what says so, which only
 *  people change. */
export function useAlarms(onUnauthorised: () => void, pollMs = 3000): Alarms {
  const ask = useAsk(onUnauthorised);
  const [open, setOpen] = useState<Open | null>(null);
  const [rules, setRules] = useState<Rule[] | null>(null);
  const [tables, setTables] = useState<CodeTable[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const loadOpen = useCallback(async () => {
    const r = await ask<Open>("GET", "/v1/alarms?open=true");
    if (r.ok) setOpen(r.data);
    setError(r.ok ? null : r.failure.error);
  }, [ask]);
  const loadRules = useCallback(async () => {
    const [r, t] = await Promise.all([
      ask<{ rules: Rule[] }>("GET", "/v1/alarm-rules"),
      ask<{ code_tables: CodeTable[] }>("GET", "/v1/code-tables"),
    ]);
    if (r.ok) setRules(r.data.rules);
    if (t.ok) setTables(t.data.code_tables);
  }, [ask]);

  useEffect(() => {
    void loadOpen();
    void loadRules();
    const timers = [setInterval(() => void loadOpen(), pollMs), setInterval(() => void loadRules(), 10 * pollMs)];
    return () => timers.forEach(clearInterval);
  }, [loadOpen, loadRules, pollMs]);

  const actions = useMemo(() => {
    const write = async (load: () => Promise<void>, method: "POST" | "PUT" | "DELETE", path: string, body?: unknown) => {
      const r = await ask(method, path, body);
      if (r.ok) await load();
      return r.ok ? [] : r.failure.problems.length > 0 ? r.failure.problems : lines(r.failure);
    };
    const save = (what: string) => (body: object, id?: number) =>
      write(loadRules, id === undefined ? "POST" : "PUT", `/v1/${what}${id === undefined ? "" : `/${id}`}`, body);
    return {
      acknowledge: (ids: number[], comment: string) =>
        write(loadOpen, "POST", "/v1/alarms:acknowledge", { ids, comment: comment.trim() || undefined }),
      saveRule: save("alarm-rules"),
      removeRule: (id: number) => write(loadRules, "DELETE", `/v1/alarm-rules/${id}`),
      saveTable: save("code-tables"),
      removeTable: (id: number) => write(loadRules, "DELETE", `/v1/code-tables/${id}`),
    };
  }, [ask, loadOpen, loadRules]);

  return { open, rules, tables, error, ...actions };
}

/** What was wrong, newest first and a page at a time. `query` is what is
 *  asked for, as the address has it, and it is asked again when `again`
 *  changes. */
export function useAlarmHistory(onUnauthorised: () => void, query: string, again = "") {
  const ask = useAsk(onUnauthorised);
  const [alarms, setAlarms] = useState<Alarm[] | null>(null);
  const [more, setMore] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const read = useCallback(
    async (before: number | null) => {
      const r = await ask<{ alarms: Alarm[]; more: boolean }>("GET", `/v1/alarms?${query}${before === null ? "" : `&before=${before}`}`);
      return r;
    },
    [ask, query],
  );
  useEffect(() => {
    let live = true;
    void read(null).then((r) => {
      if (!live) return;
      setError(r.ok ? null : r.failure.error);
      if (r.ok) {
        setAlarms(r.data.alarms);
        setMore(r.data.more);
      }
    });
    return () => {
      live = false;
    };
  }, [read, again]);

  const older = async () => {
    const last = alarms?.at(-1);
    if (last === undefined) return;
    const r = await read(last.id);
    setError(r.ok ? null : r.failure.error);
    if (r.ok) {
      setAlarms((had) => (had?.at(-1)?.id === last.id ? [...had, ...r.data.alarms] : had));
      setMore(r.data.more);
    }
  };
  return { alarms, more, error, older };
}
