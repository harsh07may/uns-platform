import { useCallback, useState } from "react";
import { clear, read, save, sessionStore, type Store } from "./token";

/**
 * The token the console holds, for this tab.
 *
 * `refused` is kept apart from "there is no token" because they read the same
 * on screen and are not the same event: a token that was never given needs
 * asking for, and one the API has started refusing needs saying so, or the
 * person pastes the same string again and watches it fail.
 */
export interface TokenState {
  token: string | null;
  /** The API refused the token we had. */
  refused: boolean;
  /** Stores what was pasted. `false` means it was not a token. */
  submit: (input: string) => boolean;
  /** Drops it, on purpose. */
  forget: () => void;
  /** Called when the API answers 401: drops it and says it was refused. */
  reject: () => void;
}

export function useToken(store: Store | null = sessionStore()): TokenState {
  const [token, setToken] = useState<string | null>(() => read(store));
  const [refused, setRefused] = useState(false);

  const submit = useCallback(
    (input: string) => {
      const stored = save(store, input);
      if (stored === null) return false;
      setToken(stored);
      setRefused(false);
      return true;
    },
    [store],
  );

  const forget = useCallback(() => {
    clear(store);
    setToken(null);
    setRefused(false);
  }, [store]);

  const reject = useCallback(() => {
    clear(store);
    setToken(null);
    setRefused(true);
  }, [store]);

  return { token, refused, submit, forget, reject };
}
