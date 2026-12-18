import { useCallback, useState } from "react";
import { send, shouldRaiseGate, type Failure } from "./client";
import { verdictAfterRefusal, verdictOf, verdictOfWrite, type Verdict } from "./verdict";
import { blankDraft, fromDocument, type Draft } from "../lib/modelDraft";

/**
 * The model lifecycle, from the console.
 *
 * Four endpoints, which have existed since I6.4 and which only `curl` called:
 * `GET /v1/models/{revision}` to read one, `POST /v1/models:validate` to ask
 * without writing, `POST /v1/models` to write a draft, and
 * `POST /v1/models/{revision}/activate` to make it the line's.
 *
 * The order is deliberate and it is the whole of the screen's safety. A draft
 * publishes nothing, so writing one is cheap and reversible; activating is
 * what starts values flowing to a topic, and it is the only step the API can
 * refuse on grounds the editor cannot check -- another line already
 * publishing to a path this one claims. So validate is offered before draft,
 * the refusals a validate found are shown before activate is offered, and
 * activate is never the same click as save.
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
  /** Opening an existing revision to edit a copy of it. */
  open: (revision: string) => void;
  /** A new model for a line, with its root fixed. */
  create: (root: string) => void;
  close: () => void;
  change: (draft: Draft) => void;
  /** Ask the API without writing anything. */
  check: (document: Record<string, unknown>) => void;
  /** Write the draft. */
  save: (document: Record<string, unknown>) => void;
  /** Make a stored draft the line's active revision. */
  activate: (revision: string) => void;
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

export function useModelEditor(token: string | null, onUnauthorised: () => void): ModelEditor {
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
          path: `/v1/models/${encodeURIComponent(revision)}`,
          token,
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
        // A new revision, blank. Giving an edited model the revision it was
        // read under does not replace the old one -- the row stays and both
        // would publish to the same topics, which the engine refuses at boot.
        setDraft({ ...loaded, revision: "" });
      })();
    },
    [token, onUnauthorised],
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
    setFailure(null);
    setVerdict(null);
    setDraft(next);
  }, []);

  const check = useCallback(
    (document: Record<string, unknown>) => {
      setFailure(null);
      setVerdict(null);
      setWorking(true);
      void (async () => {
        const result = await send<unknown>({
          method: "POST",
          path: "/v1/models:validate",
          token,
          body: document,
        });
        setWorking(false);
        if (!result.ok) {
          if (shouldRaiseGate(result.failure)) onUnauthorised();
          setFailure(result.failure);
          return;
        }
        setVerdict(verdictOf(result.data));
      })();
    },
    [token, onUnauthorised],
  );

  const save = useCallback(
    (document: Record<string, unknown>) => {
      const revision = String(document.revision ?? "");
      clear();
      setWorking(true);
      void (async () => {
        const result = await send<unknown>({
          method: "POST",
          path: "/v1/models",
          token,
          body: document,
        });
        setWorking(false);
        if (!result.ok) {
          if (shouldRaiseGate(result.failure)) onUnauthorised();
          setFailure(result.failure);
          return;
        }
        const body = result.data as Record<string, unknown>;
        setStored({
          revision: typeof body.revision === "string" ? body.revision : revision,
          state: typeof body.state === "string" ? body.state : "draft",
        });
        // A write answers with the same reachability it would have answered a
        // validate with, including the refusals an activation would hit. Kept
        // so the screen does not have to ask twice to know whether activating
        // is going to work.
        setVerdict(verdictOfWrite(result.data));
      })();
    },
    [token, onUnauthorised],
  );

  const activate = useCallback(
    (revision: string) => {
      setFailure(null);
      setActivated(null);
      setWorking(true);
      void (async () => {
        const result = await send<unknown>({
          method: "POST",
          path: `/v1/models/${encodeURIComponent(revision)}/activate`,
          token,
          body: {},
        });
        setWorking(false);
        if (!result.ok) {
          if (shouldRaiseGate(result.failure)) onUnauthorised();
          setFailure(result.failure);
          // A 409 carries the collisions that stopped it. They belong beside
          // the document, not only in the sentence.
          setVerdict((v) => verdictAfterRefusal(v, result.failure.body));
          return;
        }
        setActivated(revision);
        setStored((s) => (s === null ? { revision, state: "active" } : { ...s, state: "active" }));
      })();
    },
    [token, onUnauthorised],
  );

  return {
    draft,
    base,
    open,
    create,
    close,
    change,
    check,
    save,
    activate,
    loading,
    working,
    failure,
    verdict,
    stored,
    activated,
  };
}
