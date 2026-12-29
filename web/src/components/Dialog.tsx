import { useLayoutEffect, useRef, type ReactNode } from "react";

/**
 * One thing to do, over the page it belongs to.
 *
 * The browser's own dialog, so the page behind cannot be reached, Escape
 * closes it and the focus goes back to where it was. Clicking beside it does
 * nothing: that is too easy to do by accident with a form half filled in.
 */
export function Dialog({
  title,
  onClose,
  locked = false,
  children,
}: {
  title: string;
  onClose: () => void;
  /** Escape does not close it either. For something that is shown only once. */
  locked?: boolean;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);

  return (
    <dialog
      ref={ref}
      className="dialog"
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault();
        if (!locked) onClose();
      }}
      // A browser lets a second Escape through whatever `onCancel` says.
      onClose={() => {
        const dialog = ref.current;
        if (dialog === null || dialog.open) return;
        if (locked) dialog.showModal();
        else onClose();
      }}
    >
      <h2 className="dialog__title">{title}</h2>
      {children}
    </dialog>
  );
}

/** What a form in a dialog ends with. */
export function DialogActions({
  submit,
  ready = true,
  danger = false,
  onCancel,
}: {
  submit: string;
  ready?: boolean;
  danger?: boolean;
  onCancel: () => void;
}) {
  return (
    <div className="dialog__actions">
      <button type="button" className="form__cancel" onClick={onCancel}>
        Cancel
      </button>
      <button type="submit" className={danger ? "door__submit is-danger" : "door__submit"} disabled={!ready}>
        {submit}
      </button>
    </div>
  );
}
