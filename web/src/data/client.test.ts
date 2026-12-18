import assert from "node:assert/strict";
import { test } from "node:test";
import {
  interpret,
  lines,
  send,
  shouldRaiseGate,
  warningsOf,
  type Failure,
} from "./client.ts";

const failure = (r: ReturnType<typeof interpret>): Failure => {
  assert.equal(r.ok, false, "expected a refusal");
  return (r as { ok: false; failure: Failure }).failure;
};

test("a 2xx carries its body through", () => {
  const r = interpret<{ lines: number[] }>(200, { lines: [1, 2] });
  assert.equal(r.ok, true);
  assert.deepEqual(r.ok && r.data, { lines: [1, 2] });
});

/** The reason every status is read rather than only the status: the API
 *  already wrote the sentence a person needs, and a console that printed
 *  "422" would send them to curl to find out what they typed wrong. */
test("the apis own words are what gets shown", () => {
  const f = failure(
    interpret(422, {
      error: "this configuration is not one the gateway would accept",
      problems: ["sources[0].opcua is missing", "revision must be positive"],
    }),
  );
  assert.equal(f.error, "this configuration is not one the gateway would accept");
  assert.deepEqual(f.problems, ["sources[0].opcua is missing", "revision must be positive"]);
  assert.deepEqual(lines(f), [
    "this configuration is not one the gateway would accept",
    "sources[0].opcua is missing",
    "revision must be positive",
  ]);
});

/** A 409 is the one refusal that answers itself. Dropping `next_revision`
 *  would leave somebody guessing at a number the reply already holds. */
test("a revision conflict says which revision to use instead", () => {
  const f = failure(
    interpret(409, {
      error: "revision 3 is at or below what gw1 is already running",
      revision: 3,
      running_revision: 4,
      next_revision: 5,
    }),
  );
  assert.equal(f.next_revision, 5);
  assert.deepEqual(lines(f), [
    "revision 3 is at or below what gw1 is already running",
    "The next revision this gateway will accept is 5.",
  ]);
});

test("a 401 is the one refusal that has to raise the gate", () => {
  assert.equal(failure(interpret(401, { error: "a bearer token is required" })).unauthorised, true);
  for (const status of [400, 403, 404, 409, 422, 500, 503]) {
    assert.equal(
      failure(interpret(status, { error: "no" })).unauthorised,
      false,
      `${status} was treated as an authentication problem`,
    );
  }
});

/** "The broker would not take it, so nothing changed" and "we never reached
 *  the API, so nothing is known" are two different things to do next. */
test("a service that refused and a service that never answered are kept apart", () => {
  const refused = failure(interpret(503, { error: "the configuration could not be published" }));
  assert.equal(refused.unreachable, false);
  assert.equal(refused.error, "the configuration could not be published");

  const silent = failure(interpret(0, null, true));
  assert.equal(silent.unreachable, true);
  assert.match(silent.error, /did not answer/);
  assert.match(silent.error, /nothing has changed/);
});

test("a reply with no body still says something a person can read", () => {
  const f = failure(interpret(500, null));
  assert.equal(f.error, "the control API refused this with 500");
  assert.deepEqual(f.problems, []);
});

test("warnings are read off an accepted reply and rubbish in them is dropped", () => {
  assert.deepEqual(
    warningsOf({
      warnings: [
        { kind: "gateway_not_configured", message: "no configuration is published for \"gw2\"" },
        { kind: 7, message: "a finding whose kind came through wrong is still a finding" },
        { kind: "no_message" },
        "not an object",
      ],
    }),
    [
      { kind: "gateway_not_configured", message: 'no configuration is published for "gw2"' },
      { kind: "warning", message: "a finding whose kind came through wrong is still a finding" },
    ],
  );
  assert.deepEqual(warningsOf({ warnings: "nope" }), []);
  assert.deepEqual(warningsOf(null), []);

  const r = interpret(201, { revision: "r1", warnings: [{ kind: "k", message: "m" }] });
  assert.deepEqual(r.ok && r.warnings, [{ kind: "k", message: "m" }]);
});

/** A call with no token is refused here rather than sent: the API would refuse
 *  it, count it on `control_unauthorised_total` and record it in the trail,
 *  and the person would learn nothing they did not know. */
test("a call with no token is not sent at all", async () => {
  let called = false;
  const r = await send({
    path: "/v1/lines",
    token: null,
    fetcher: async () => {
      called = true;
      return new Response("{}", { status: 200 });
    },
  });
  assert.equal(called, false, "a tokenless call was sent to the API");
  assert.equal(failure(r).unauthorised, true);
});

/** The condition both data hooks use. It was `failure.unauthorised` in each
 *  of them, and it greeted a first-time visitor with "the control API refused
 *  that token" about a token they had never typed. */
test("only a token the api refused raises the gate", async () => {
  const absent = failure(await send({ path: "/v1/lines", token: null }));
  const refused = failure(interpret(401, { error: "a bearer token is required" }));
  const silent = failure(interpret(0, null, true));
  const invalid = failure(interpret(422, { error: "no" }));

  assert.equal(shouldRaiseGate(refused), true);
  assert.equal(shouldRaiseGate(absent), false, "a console with no token has nothing to report");
  assert.equal(shouldRaiseGate(silent), false);
  assert.equal(shouldRaiseGate(invalid), false);
});

/** Greeting a first-time visitor with "the control API refused that token"
 *  about a token they never typed is what happens when these are one flag. */
test("never having a token is not the same as having one refused", async () => {
  const absent = await send({ path: "/v1/lines", token: null });
  assert.equal(failure(absent).withoutToken, true);

  const refused = await send({
    path: "/v1/lines",
    token: "not-the-token",
    fetcher: async () => new Response(JSON.stringify({ error: "a bearer token is required" }), {
      status: 401,
    }),
  });
  assert.equal(failure(refused).unauthorised, true);
  assert.equal(
    failure(refused).withoutToken,
    false,
    "a token the API refused was reported as no token at all",
  );

  // And neither reads as the other kind of silence.
  assert.equal(failure(absent).unreachable, false);
  assert.equal(failure(refused).unreachable, false);
});

test("the token and the body go out as the api expects them", async () => {
  const calls: { url: string; init: RequestInit }[] = [];
  const r = await send<{ ok: boolean }>({
    method: "PUT",
    path: "/v1/gateways/gw1/config",
    token: "abc123",
    body: { gateway_id: "gw1", revision: 2 },
    fetcher: async (url, init) => {
      calls.push({ url: String(url), init: init as RequestInit });
      return new Response(JSON.stringify({ ok: true }), { status: 202 });
    },
  });
  assert.equal(r.ok, true);
  assert.equal(calls.length, 1, "the call was sent more than once");
  const { url, init } = calls[0];
  assert.equal(url, "/v1/gateways/gw1/config");
  assert.equal(init.method, "PUT");
  const headers = init.headers as Record<string, string>;
  assert.equal(headers.authorization, "Bearer abc123");
  assert.equal(headers["content-type"], "application/json");
  assert.equal(init.body, '{"gateway_id":"gw1","revision":2}');
});

test("a get carries no content type, because it carries no content", async () => {
  let headers: Record<string, string> = {};
  await send({
    path: "/v1/lines",
    token: "abc123",
    fetcher: async (_url, init) => {
      headers = (init as RequestInit).headers as Record<string, string>;
      return new Response("{}", { status: 200 });
    },
  });
  assert.equal(headers["content-type"], undefined);
  assert.equal(headers.accept, "application/json");
});

test("a network error and a reply that is not json both read as unreachable", async () => {
  const thrown = await send({
    path: "/v1/lines",
    token: "abc123",
    fetcher: async () => {
      throw new TypeError("Failed to fetch");
    },
  });
  assert.equal(failure(thrown).unreachable, true);

  const html = await send({
    path: "/v1/lines",
    token: "abc123",
    fetcher: async () => new Response("<html>502 Bad Gateway</html>", { status: 502 }),
  });
  assert.equal(failure(html).unreachable, true, "a proxy's error page was read as a refusal");
});

test("an empty body on a success is a success", async () => {
  const r = await send({
    method: "DELETE",
    path: "/v1/models/r1",
    token: "abc123",
    fetcher: async () => new Response(null, { status: 204 }),
  });
  assert.equal(r.ok, true);
  assert.deepEqual(r.ok && r.warnings, []);
});
