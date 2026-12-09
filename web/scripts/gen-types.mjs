// Generates src/types/*.d.ts from the six wire schemas, the same six that
// Makefile's gen-go and gen-rust generate Go and Rust from. The schema
// descriptions come through as JSDoc, so the console's editor shows the same
// prose the gateway and historian were written against.
//
// Run: node scripts/gen-types.mjs   (or `make gen-ts` from the repository root)
//
// model.schema.json is deliberately not generated here, for the reason the
// Makefile gives: it is the engine's own configuration, not a wire message.
//
// What this generator CANNOT do, and the reason src/types/api.ts is written by
// hand: json-schema-to-typescript renders `oneOf` as a real union, which is
// more than go-jsonschema manages, but it cannot express the pairing rule that
// a protocol discriminator constrains its settings object. That rule is
// enforced by NarrowedSource in api.ts. See
// docs/superpowers/specs/2026-12-09-ui-and-three-protocols-design.md.

import { readdirSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { compileFromFile } from "json-schema-to-typescript";

const schemaDir = fileURLToPath(new URL("../../schemas/", import.meta.url));
const outDir = fileURLToPath(new URL("../src/types/", import.meta.url));

const NOT_GENERATED = new Set(["model.schema.json"]);

const schemas = readdirSync(schemaDir)
  .filter((f) => f.endsWith(".schema.json"))
  .filter((f) => !NOT_GENERATED.has(f))
  .sort();

for (const file of schemas) {
  const base = file.replace(/\.schema\.json$/, "");
  const ts = await compileFromFile(schemaDir + file, {
    bannerComment: "",
    cwd: schemaDir,
    additionalProperties: false,
    declareExternallyReferenced: true,
    style: { singleQuote: false },
  });
  writeFileSync(outDir + base + ".d.ts", ts);
  console.log(`  json2ts ${base} -> src/types/${base}.d.ts`);
}
