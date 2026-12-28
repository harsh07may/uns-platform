import { useCallback, useState } from "react";
import { send, shouldRaiseGate, type Failure } from "./client";
import { isTaken, nextStep, verdictAfterRefusal, verdictOf, verdictOfWrite, type Verdict } from "./verdict";
import { blankDraft, fromDocument, nextRevision, toDocument, type Draft } from "../lib/modelDraft";

/**
 * A line, from the console: read one, change it, start it.
 *
 * Starting is one action for a person and three for the API, in an order that
 * is the screen's safety. The document is checked first, which writes nothing.
 * Only one with nothing to say about it is stored and made the line's; a
 * refusal, or a warning nobody has accepted, stops before anything is written.
 */

export type { Verdict };

export interface Stored {
  revision: string;
  state: string;
}

export interface ModelEditor {
  /** The model being edited, or `null` when the editor is closed. */
  draft: Draft | null;
  /**
   * The stored revision this draft is being compared against, when it was
   * opened from one. `null` for a model started from nothing.
   */
  base: Draft | null;
  /** Opening what a line runs, to change it. */
  open: (revision: string) => void;
  /** A new line, starting from where it probably belongs. */
  create: (root: string) => void;
  close: () => void;
  change: (draft: Draft) => void;
  /** Check, store and run it. `anyway` accepts what the check warned about. */
  start: (anyway?: boolean) => void;
  /** Store it without running it. */
  keep: () => void;
  loading: boolean;
  working: boolean;
  /** The last refusal, cleared when anything is edited or sent again. */
  failure: Failure | null;
  /** What the last validate or write said about the document. */
  verdict: Verdict | null;
  /** The revision last written, and what state it is in. */
  stored: Stored | null;
  /** The revision last activated. */
  activated: string | null;
}

/** `revisions` are the names already taken, as far as the list of lines knows. */
export function useModelEditor(onUnauthorised: () => void, revisions: string[]): ModelEditor {
  const [draft, setDraft] = useState<Draft | null>(null);
  const [base, setBase] = useState<Draft | null>(null);
  const [loading, setLoading] = useState(false);
  const [working, setWorking] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [verdict, setVerdict] = useState<Verdict | null>(null);
  const [stored, setStored] = useState<Stored | null>(null);
  const [activated, setActivated] = useState<string | null>(null);

  const clear = () => {
    setFailure(null);
    setVerdict(null);
    setStored(null);
    setActivated(null);
  };

  const open = useCallback(
    (revision: string) => {
      clear();
      setLoading(true);
      void (async () => {
        const result = await send<unknown>({
          path: `/v1/lines/revisions/${encodeURIComponent(revision)}`,
        });
        setLoading(false);
        if (!result.ok) {
          if (shouldRaiseGate(result.failure)) onUnauthorised();
          setFailure(result.failure);
          return;
        }
        const loaded = fromDocument(result.data);
        // The stored one is kept beside the draft so the screen can show what
        // activating would change. A copy, not the same object: the draft is
        // edited and the comparison must not move with it.
        setBase(fromDocument(result.data));
        // Stored under a new revision, named when it is. What a revision means
        // never changes, since every stored value carries the one it came from.
        setDraft(loaded);
      })();
    },
    [onUnauthorised],
  );

  const create = useCallback((root: string) => {
    clear();
    setBase(null);
    setDraft(blankDraft(root, ""));
  }, []);

  const close = useCallback(() => {
    clear();
    setBase(null);
    setDraft(null);
  }, []);

  const change = useCallback((next: Draft) => {
    // A verdict is about the document that was sent, so it stops being true
    // the moment the document changes. Leaving it up would have somebody
    // activating on the strength of a check of something else.
    clear();
    setDraft(next);
  }, []);

  const failed = (f: Failure) => {
    if (shouldRaiseGate(f)) onUnauthorised();
    setFailure(f);
  };

  /** Stores the draft under the next free name, and answers with it. */
  const store = async (d: Draft): Promise<string | null> => {
    const taken = [...revisions];
    // Somebody else may have taken the name since the list was read. A few
    // tries, and then it is said rather than tried for ever.
    for (let left = 5; ; left -= 1) {
      const revision = nextRevision(d.root, taken);
      const r = await send<unknown>({ method: "POST", path: "/v1/lines/revisions", body: toDocument(d, revision) });
      if (r.ok) {
        setStored({ revision, state: "draft" });
        setVerdict(verdictOfWrite(r.data));
        return revision;
      }
      if (left === 0 || !isTaken(r.failure.status, r.failure.body)) {
        failed(r.failure);
        return null;
      }
      taken.push(revision);
    }
  };

  const run = async (d: Draft, anyway: boolean) => {
    const checked = await send<unknown>({
      method: "POST",
      path: "/v1/lines:validate",
      body: toDocument(d, stored?.revision ?? nextRevision(d.root, revisions)),
    });
    if (!checked.ok) return failed(checked.failure);
    const said = verdictOf(checked.data);
    setVerdict(said);
    if (nextStep(said, anyway) !== "go") return;

    // Already stored, and not changed since: `change` forgets it.
    const revision = stored?.revision ?? (await store(d));
    if (revision === null) return;
    const r = await send<unknown>({
      method: "POST",
      path: `/v1/lines/revisions/${encodeURIComponent(revision)}/activate`,
      body: {},
    });
    if (!r.ok) {
      failed(r.failure);
      // A 409 carries the collisions that stopped it. They belong beside the
      // document, not only in the sentence.
      setVerdict((v) => verdictAfterRefusal(v, r.failure.body));
      return;
    }
    setStored({ revision, state: "active" });
    setActivated(revision);
  };

  const whileWorking = (what: (d: Draft) => Promise<unknown>) => {
    if (draft === null || working) return;
    setFailure(null);
    setVerdict(null);
    setWorking(true);
    void what(draft).finally(() => setWorking(false));
  };
  const start = (anyway = false) => whileWorking((d) => run(d, anyway));
  const keep = () => whileWorking(store);

  return {
    draft,
    base,
    open,
    create,
    close,
    change,
    start,
    keep,
    loading,
    working,
    failure,
    verdict,
    stored,
    activated,
  };
}
