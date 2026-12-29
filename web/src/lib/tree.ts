import type { Quality, Reading, TreeNode } from "../types/api";

const WORSE: Record<Quality, number> = { good: 0, stale: 1, bad: 2 };

/** The worse of two qualities, so a branch reports the worst leaf beneath it. */
export function worse(a: Quality, b: Quality): Quality {
  return WORSE[b] > WORSE[a] ? b : a;
}

/**
 * The branch the console shows: the one a person picked, or until then the
 * first line's, so it opens on data rather than on how to find data. Worked out
 * from the current snapshot every time, because the first one is the bundled
 * example and naming its line on a real plant would be a lie. Empty when there
 * is no line.
 */
export function branchToShow(picked: string | null, models: { root: string }[]): string {
  return picked ?? models[0]?.root ?? "";
}

/**
 * Builds the contextualised tree from a flat list of readings.
 *
 * The UNS path *is* the hierarchy — `demo/lab/assembly/line1/chute_1/state/parts_sorted`
 * is eight levels of it — so no separate structure is fetched or stored. A
 * branch carries the worst quality beneath it, which is what lets a collapsed
 * subtree still tell you something is wrong inside it.
 */
export function buildTree(readings: Reading[]): TreeNode[] {
  const roots: TreeNode[] = [];

  for (const reading of readings) {
    const segments = reading.path.split("/");
    let level = roots;
    let prefix = "";

    segments.forEach((name, i) => {
      prefix = prefix ? `${prefix}/${name}` : name;
      const leaf = i === segments.length - 1;
      let node = level.find((n) => n.name === name);
      if (!node) {
        node = {
          name,
          path: prefix,
          children: [],
          reading: null,
          worst_quality: "good",
          leaf_count: 0,
        };
        level.push(node);
      }
      node.worst_quality = worse(node.worst_quality, reading.quality);
      node.leaf_count += 1;
      if (leaf) node.reading = reading;
      level = node.children;
    });
  }

  const sortTree = (nodes: TreeNode[]) => {
    nodes.sort((a, b) => a.name.localeCompare(b.name));
    nodes.forEach((n) => sortTree(n.children));
  };
  sortTree(roots);
  return roots;
}

/** Every folder, which is what "Expand all" opens. */
export function foldersOf(nodes: TreeNode[]): string[] {
  return nodes.flatMap((n) => (n.children.length > 0 ? [n.path, ...foldersOf(n.children)] : []));
}

/** The folders to open so that `path` can be seen. */
export function foldersAbove(path: string): string[] {
  const segments = path.split("/");
  return segments.slice(1).map((_, i) => segments.slice(0, i + 1).join("/"));
}

/** Every leaf at or beneath `path`, in tree order. */
export function leavesUnder(nodes: TreeNode[], path: string): Reading[] {
  const out: Reading[] = [];
  const walk = (n: TreeNode) => {
    if (n.reading && (n.path === path || n.path.startsWith(`${path}/`))) out.push(n.reading);
    n.children.forEach(walk);
  };
  nodes.forEach(walk);
  return out;
}

/** The node at `path`, or null. */
export function nodeAt(nodes: TreeNode[], path: string): TreeNode | null {
  let found: TreeNode | null = null;
  const walk = (n: TreeNode) => {
    if (n.path === path) found = n;
    else if (path.startsWith(`${n.path}/`)) n.children.forEach(walk);
  };
  nodes.forEach(walk);
  return found;
}
