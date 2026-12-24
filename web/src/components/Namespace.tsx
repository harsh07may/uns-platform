import { useState } from "react";
import type { TreeNode } from "../types/api";
import { Icon } from "./Icon";
import { Lamp } from "./Lamp";

/**
 * The contextualised namespace. The UNS path is the hierarchy, so this is a
 * view of the paths themselves — nothing separate is stored or fetched.
 *
 * A branch shows the worst quality beneath it, which is the point of
 * collapsing one: a closed subtree still tells you something inside it is
 * stale.
 */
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
  const [open, setOpen] = useState<Set<string>>(() => {
    const start = new Set<string>();
    const seed = (list: TreeNode[], depth: number) => {
      for (const n of list) {
        if (depth < 4 && n.children.length) {
          start.add(n.path);
          seed(n.children, depth + 1);
        }
      }
    };
    seed(nodes, 0);
    return start;
  });

  const toggle = (path: string) =>
    setOpen((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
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
            <span className="tree-row__count">{node.leaf_count}</span>
          </button>
          {branch && isOpen ? render(node.children, depth + 1) : null}
        </div>
      );
    });

  return <nav className="namespace" aria-label="Namespace">{render(nodes, 0)}</nav>;
}
