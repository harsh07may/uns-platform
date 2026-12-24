import { passwordOf, settingsOf, type Draft } from "../lib/connection";
import { readAnswer, type Answer } from "../lib/discovery";
import { send, shouldRaiseGate } from "./client";

export type Tried = { ok: true } | { ok: false; why: string };

export interface Device {
  /** Whether it answers with these settings. */
  test: (d: Draft) => Promise<Tried>;
  /** What it has, at `path` or at the top. */
  browse: (d: Draft, path?: string) => Promise<Answer>;
}

/** Asking a device something before, or without, saving it. `id` is the stored
 *  connection being changed, whose password is used while it is not retyped. */
export function deviceOf(onUnauthorised: () => void, id?: number, settings?: Record<string, unknown>): Device {
  const ask = async (what: "test" | "browse", d: Draft, path?: string) => {
    const r = await send<unknown>({
      method: "POST",
      path: `/v1/connections:${what}`,
      body: { protocol: d.protocol, settings: settingsOf(d, settings), password: passwordOf(d, id !== undefined), id, path },
    });
    if (!r.ok && shouldRaiseGate(r.failure)) onUnauthorised();
    return r;
  };
  const refusal = (f: { error: string; problems: string[] }) => (f.problems.length > 0 ? f.problems.join(". ") : f.error);
  return {
    test: async (d) => {
      const r = await ask("test", d);
      if (!r.ok) return { ok: false, why: refusal(r.failure) };
      const body = r.data as { ok?: boolean; reason?: string | null };
      return body.ok === true ? { ok: true } : { ok: false, why: body.reason ?? "it gave no reason" };
    },
    browse: async (d, path) => {
      const r = await ask("browse", d, path);
      if (r.ok) return readAnswer(r.data);
      return { ...readAnswer({ protocol: d.protocol }), status: "failed", error: refusal(r.failure) };
    },
  };
}
