import { useEffect, useState } from "react";
import type { TreeNode } from "../types/api";
import { foldersAbove, foldersOf } from "../lib/tree";
import { Icon } from "./Icon";
import { Lamp } from "./Lamp";
import { label } from "./trend-shape";

/** The tree of everything collected. A folder opens and shows its tags beside
 *  the tree; a tag shows its own page there. */
export function Namespace({
  nodes,
  selected,
  onSelect,
}: {
  nodes: TreeNode[];
  selected: string;
  onSelect: (path: string) => void;
}) {
  // Branches down to the line are open to begin with; a console that opens on
  // a single collapsed root makes you click four times to see anything.
  const [open, setOpen] = useState<Set<string>>(
    () => new Set(foldersOf(nodes).filter((path) => path.split("/").length <= 4)),
  );

  // What is shown beside the tree can be seen in it, also when it was reached
  // from the table or from an address.
  useEffect(() => {
    setOpen((prev) => new Set([...prev, ...foldersAbove(selected)]));
  }, [selected]);

  const toggle = (path: string) =>
    setOpen((prev) => {
      const next = new Set(prev);
      if (!next.delete(path)) next.add(path);
      return next;
    });

  const render = (list: TreeNode[], depth: number): React.ReactNode =>
    list.map((node) => {
      const branch = node.children.length > 0;
      const isOpen = open.has(node.path);
      return (
        <div key={node.path}>
          <button
            type="button"
            className="tree-row"
            style={{ paddingLeft: 8 + depth * 12 }}
            aria-current={node.path === selected}
            aria-expanded={branch ? isOpen : undefined}
            onClick={() => {
              onSelect(node.path);
              if (branch) toggle(node.path);
            }}
          >
            <span className={`tree-row__twist${isOpen ? " is-open" : ""}`}>
              {branch ? <Icon name="chevron" size={14} /> : null}
            </span>
            <Lamp quality={node.worst_quality} title={`worst quality here: ${node.worst_quality}`} />
            <span className="tree-row__name" title={node.name}>{node.name}</span>
            <span className="tree-row__count">
              {branch || !node.reading ? node.leaf_count : label(node.reading.value)}
            </span>
          </button>
          {branch && isOpen ? render(node.children, depth + 1) : null}
        </div>
      );
    });

  return (
    <nav className="namespace" aria-label="Data Catalog">
      <div className="namespace__bar">
        <button type="button" className="link" onClick={() => setOpen(new Set(foldersOf(nodes)))}>
          Expand all
        </button>
        <button type="button" className="link" onClick={() => setOpen(new Set())}>
          Collapse all
        </button>
      </div>
      {render(nodes, 0)}
    </nav>
  );
}
