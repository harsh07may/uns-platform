import { foldersAbove } from "../lib/tree";

/** Where this is in the tree, with every folder above it a way back up. */
export function Crumbs({ path, onOpen }: { path: string; onOpen: (path: string) => void }) {
  const last = path.split("/").at(-1);
  return (
    <h2 className="head__path">
      {foldersAbove(path).map((folder) => (
        <span key={folder}>
          <button type="button" className="head__up" onClick={() => onOpen(folder)}>
            {folder.split("/").at(-1)}
          </button>
          /
        </span>
      ))}
      {last || "—"}
    </h2>
  );
}
