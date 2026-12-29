import { useEffect, useRef, type RefObject } from "react";

/** Closes what floats above the page: Escape, a click beside it and moving on
 *  with the keyboard all do. `close` is told whether it was Escape. */
export function useDismiss(whole: RefObject<HTMLElement>, open: boolean, close: (escaped: boolean) => void) {
  const latest = useRef(close);
  latest.current = close;
  useEffect(() => {
    if (!open) return;
    const beside = (e: Event) => {
      if (!whole.current?.contains(e.target as Node)) latest.current(false);
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") latest.current(true);
    };
    addEventListener("pointerdown", beside);
    addEventListener("focusin", beside);
    addEventListener("keydown", escape);
    return () => {
      removeEventListener("pointerdown", beside);
      removeEventListener("focusin", beside);
      removeEventListener("keydown", escape);
    };
  }, [whole, open]);
}
