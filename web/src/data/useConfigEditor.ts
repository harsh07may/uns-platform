import { useCallback, useState } from "react";
import { send, shouldRaiseGate, type Failure, type Warning } from "./client";
import { blankDraft, fromDocument, type Draft } from "../lib/gatewayDraft";

/** What `GET /v1/gateways/{id}/config` answers. */
interface ConfigReply {
  gateway_id: string;
  desired: unknown;
  reported: unknown;
  next_revision: number;
  detail: string[];
}

export interface Editor {
  /** The configuration being edited, or `null` when the form is closed. */
  draft: Draft | null;
  /** Editing an existing gateway, so its id addresses the document. */
  idLocked: boolean;
  /** Open the form on an existing gateway, reading what is retained for it. */
  edit: (gatewayId: string) => void;
  /** Open the form empty, for a gateway nothing is retained for. */
  create: () => void;
  close: () => void;
  change: (draft: Draft) => void;
  /** `PUT` the document. The gateway id comes from the draft. */
  publish: (document: Record<string, unknown>) => void;
  loading: boolean;
  sending: boolean;
  /** The last refusal, cleared when anything is edited or sent again. */
  failure: Failure | null;
  /** Reachability findings from the last accepted publish. */
  warnings: Warning[];
  /**
   * The gateway and revision last published, so the screen can say whether the
   * gateway has picked it up. `202 Accepted` is the broker taking a retained
   * message; a gateway running it is a later and separate event.
   */
  published: { gateway: string; revision: number } | null;
}

/**
 * Opening, editing and publishing one gateway's configuration.
 *
 * The form itself holds no async and no token. The reason the editor is a hook
 * rather than state in the component is the ordering here: a refusal has to
 * survive the re-render that follows it, and a publish has to leave behind
 * what it published so the list can be watched for the gateway picking it up.
 */
export function useConfigEditor(token: string | null, onUnauthorised: () => void): Editor {
  const [draft, setDraft] = useState<Draft | null>(null);
  const [idLocked, setIdLocked] = useState(false);
  const [loading, setLoading] = useState(false);
  const [sending, setSending] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [warnings, setWarnings] = useState<Warning[]>([]);
  const [published, setPublished] = useState<{ gateway: string; revision: number } | null>(null);

  const clear = () => {
    setFailure(null);
    setWarnings([]);
    setPublished(null);
  };

  const edit = useCallback(
    (gatewayId: string) => {
      clear();
      setLoading(true);
      setIdLocked(true);
      void (async () => {
        const result = await send<ConfigReply>({
          path: `/v1/gateways/${encodeURIComponent(gatewayId)}/config`,
          token,
        });
        setLoading(false);
        if (!result.ok) {
          if (shouldRaiseGate(result.failure)) onUnauthorised();
          // A 404 here is a gateway with nothing retained, which is a thing to
          // configure rather than an error: start the form empty on its id.
          if (result.failure.status === 404) {
            setDraft(blankDraft(gatewayId, 1));
            return;
          }
          setFailure(result.failure);
          return;
        }
        setDraft(fromDocument(result.data.desired, result.data.next_revision));
      })();
    },
    [token, onUnauthorised],
  );

  const create = useCallback(() => {
    clear();
    setIdLocked(false);
    setDraft(blankDraft("", 1));
  }, []);

  const close = useCallback(() => {
    clear();
    setDraft(null);
  }, []);

  const change = useCallback((next: Draft) => {
    // A refusal is about the document that was sent, so it stops being true
    // the moment the document changes. Leaving it up would have a person
    // re-reading a problem they have already fixed.
    setFailure(null);
    setDraft(next);
  }, []);

  const publish = useCallback(
    (document: Record<string, unknown>) => {
      const gateway = String(document.gateway_id ?? "");
      const revision = Number(document.revision ?? 0);
      clear();
      setSending(true);
      void (async () => {
        const result = await send<{ warnings?: Warning[] }>({
          method: "PUT",
          path: `/v1/gateways/${encodeURIComponent(gateway)}/config`,
          token,
          body: document,
        });
        setSending(false);
        if (!result.ok) {
          if (shouldRaiseGate(result.failure)) onUnauthorised();
          setFailure(result.failure);
          return;
        }
        setWarnings(result.warnings);
        setPublished({ gateway, revision });
        // The form stays open. The gateway has not applied anything yet, and
        // closing on 202 is how a rejection arrives with nothing on screen to
        // attach it to.
        //
        // Its revision moves on, because this one is now the floor: a person
        // who fixes the node id the gateway rejected and presses publish again
        // would otherwise be refused with a 409 for the revision the form
        // itself had filled in.
        setDraft((d) => (d === null ? d : { ...d, revision: String(revision + 1) }));
      })();
    },
    [token, onUnauthorised],
  );

  return {
    draft,
    idLocked,
    edit,
    create,
    close,
    change,
    publish,
    loading,
    sending,
    failure,
    warnings,
    published,
  };
}
