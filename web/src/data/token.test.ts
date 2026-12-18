import assert from "node:assert/strict";
import { test } from "node:test";
import { clean, clear, KEY, read, save, type Store } from "./token.ts";

/** A `Storage` that records, and one that refuses everything. */
function memory(initial?: Record<string, string>): Store & { seen: Record<string, string> } {
  const seen: Record<string, string> = { ...initial };
  return {
    seen,
    getItem: (k) => (k in seen ? seen[k] : null),
    setItem: (k, v) => {
      seen[k] = v;
    },
    removeItem: (k) => {
      delete seen[k];
    },
  };
}

const hostile: Store = {
  getItem() {
    throw new Error("blocked");
  },
  setItem() {
    throw new Error("blocked");
  },
  removeItem() {
    throw new Error("blocked");
  },
};

test("a token pasted out of a curl line or a compose file is still a token", () => {
  for (const pasted of [
    "abc123",
    "  abc123  ",
    "abc123\n",
    "Bearer abc123",
    "bearer   abc123",
    '"abc123"',
    "'abc123'",
  ]) {
    assert.equal(clean(pasted), "abc123", `${JSON.stringify(pasted)} did not clean up`);
  }
});

test("a token that contains the word bearer keeps it", () => {
  assert.equal(clean("bearer-of-bad-news"), "bearer-of-bad-news");
  assert.equal(clean("Bearer bearer abc"), null, "the remainder still has a space in it");
});

test("what is not a token is refused rather than sent and refused by the api", () => {
  // A header value cannot carry whitespace or control characters, and an empty
  // field must not read as a token at all.
  for (const bad of ["", "   ", "\n", '""', "ab cd", "ab\tcd", "ab\u0000cd", "Bearer "]) {
    assert.equal(clean(bad), null, `${JSON.stringify(bad)} was accepted`);
  }
});

test("a stored token comes back and a cleared one does not", () => {
  const store = memory();
  assert.equal(read(store), null);
  assert.equal(save(store, "Bearer abc123"), "abc123");
  assert.equal(store.seen[KEY], "abc123", "the prefix was stored rather than the token");
  assert.equal(read(store), "abc123");
  clear(store);
  assert.equal(read(store), null);
});

test("nothing is stored for something that is not a token", () => {
  const store = memory();
  assert.equal(save(store, "   "), null);
  assert.deepEqual(store.seen, {}, "an empty field was stored as a token");
});

/** Safari in private mode, a blocked third-party context, or no storage at
 *  all. None of them is a reason the console cannot be used. */
test("a storage that throws does not take the console with it", () => {
  assert.equal(read(hostile), null);
  assert.equal(save(hostile, "abc123"), "abc123", "a token that could not be persisted was lost");
  assert.doesNotThrow(() => clear(hostile));
  assert.equal(read(null), null);
  assert.equal(save(null, "abc123"), "abc123");
  assert.doesNotThrow(() => clear(null));
});

/** Rubbish in the store is rubbish somebody put there, and reading it back as
 *  a token would send a header the browser refuses. */
test("a stored value that is not a token reads as no token", () => {
  assert.equal(read(memory({ [KEY]: "ab cd" })), null);
  assert.equal(read(memory({ [KEY]: "" })), null);
});
