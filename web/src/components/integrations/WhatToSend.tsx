import { useMemo } from "react";
import type { Reading } from "../../types/api";
import { chosenPath, filterOf, sends } from "../../lib/integration";
import { buildTree, nodeAt } from "../../lib/tree";
import { Namespace } from "../Namespace";

/** Which part of the tree goes: a folder or one tag, picked from the tree. */
export function WhatToSend({
  site,
  readings,
  filter,
  change,
}: {
  site: string;
  readings: Reading[];
  filter: string;
  change: (filter: string) => void;
}) {
  const tree = useMemo(() => buildTree(readings.filter((r) => r.path.startsWith(`${site}/`))), [readings, site]);
  const path = chosenPath(filter);
  return (
    <div className="step">
      {tree.length === 0 ? (
        <p className="field__hint">There is no data yet. Everything will be sent as it comes.</p>
      ) : (
        <div className="whattosend">
          <Namespace nodes={tree} selected={path ?? ""} onSelect={(p) => change(filterOf(p, nodeAt(tree, p)?.reading != null))} />
        </div>
      )}
      <p className="wizard__sum" role="status">
        <b>{path ?? filter}</b>
        <br />
        {sends(filter, readings)}
        {filter.endsWith("/#") ? ". What is added below it later is sent as well." : ""}
      </p>
    </div>
  );
}
