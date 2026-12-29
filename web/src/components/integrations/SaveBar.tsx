/** What has not been saved yet, and why it could not be. */
export function SaveBar({ wrong, busy, onUndo, onSave }: { wrong: string[]; busy: boolean; onUndo: () => void; onSave: () => void }) {
  return (
    <div className="savebar" role="region" aria-label="Unsaved changes">
      <span className={wrong.length > 0 ? "door__error" : undefined} role="status">{wrong.length > 0 ? wrong.join(". ") : "Not saved yet"}</span>
      <button type="button" className="form__cancel" disabled={busy} onClick={onUndo}>Undo</button>
      <button type="button" className="form__publish" disabled={busy} onClick={onSave}>{busy ? "Saving…" : "Save changes"}</button>
    </div>
  );
}
