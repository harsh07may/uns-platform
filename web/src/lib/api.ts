/**
 * What `GET /v1/openapi.json` says, as the API page shows it: endpoints under
 * their label, each with who may call it and what to send.
 */

export interface Endpoint {
  method: string;
  path: string;
  summary: string;
  /** The least role that may call it, or "anybody". */
  who: string;
  query: { name: string; about: string }[];
  /** A body to copy. `null` where none is sent. */
  example: string | null;
}

export interface Group {
  name: string;
  about: string;
  endpoints: Endpoint[];
}

interface Operation {
  tags: string[];
  summary: string;
  /** Least first. Absent where nobody has to sign in. */
  "x-roles"?: string[];
  parameters?: { name: string; in: string; description?: string }[];
  requestBody?: { content: { "application/json": { example: unknown } } };
}

interface Description {
  tags: { name: string; description: string }[];
  paths: Record<string, Record<string, Operation>>;
}

function isDescription(body: unknown): body is Description {
  const d = body as Partial<Description> | null;
  return Array.isArray(d?.tags) && typeof d.paths === "object" && d.paths !== null;
}

/** `null` when the reply is not a description of an API. */
export function groupsOf(body: unknown): Group[] | null {
  if (!isDescription(body)) return null;
  const all = Object.entries(body.paths).flatMap(([path, methods]) =>
    Object.entries(methods).map(([method, op]) => ({ path, method, op })),
  );
  return body.tags
    .map((tag) => ({
      name: tag.name,
      about: tag.description,
      endpoints: all.filter(({ op }) => op.tags.includes(tag.name)).map(({ path, method, op }) => endpoint(path, method, op)),
    }))
    .filter((group) => group.endpoints.length > 0);
}

function endpoint(path: string, method: string, op: Operation): Endpoint {
  const example = op.requestBody?.content["application/json"].example;
  return {
    method: method.toUpperCase(),
    path,
    summary: op.summary,
    who: op["x-roles"]?.[0] ?? "anybody",
    query: (op.parameters ?? [])
      .filter((p) => p.in === "query")
      .map((p) => ({ name: p.name, about: p.description ?? "" })),
    example: example === undefined ? null : JSON.stringify(example, null, 2),
  };
}
