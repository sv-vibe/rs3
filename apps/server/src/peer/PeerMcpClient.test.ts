import { expect, it } from "@effect/vitest";
import { EnvironmentId, type PeerLinkError, PeerSshAddress } from "@rs3/contracts";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import { HttpClient, HttpClientError, HttpClientResponse } from "effect/http";

import * as McpInvocationContext from "../mcp/McpInvocationContext.ts";
import * as PeerLinks from "./PeerLinks.ts";
import * as PeerMcpClient from "./PeerMcpClient.ts";

const Result = Schema.Struct({ modes: Schema.String });
const unused = () => Effect.die("unused");
const node = EnvironmentId.make("environment-box");

/** One `probe` call to a linked node, answered by `http`. */
const probeThrough = Effect.fn(function* (
  http: HttpClient.HttpClient,
  links: Partial<PeerLinks.PeerLinks["Service"]> = {},
) {
  const context = yield* Layer.build(
    PeerMcpClient.layer.pipe(
      Layer.provide(Layer.succeed(HttpClient.HttpClient, http)),
      Layer.provide(
        Layer.succeed(PeerLinks.PeerLinks, {
          disabled: undefined,
          link: unused,
          unlink: unused,
          keep: unused,
          stored: unused(),
          admit: unused,
          revokeCaller: unused,
          get: unused,
          states: unused(),
          changes: Stream.never,
          call: unused,
          authenticate: unused,
          resolve: () =>
            Effect.succeed({
              link: {
                environmentId: node,
                label: "Box",
                address: PeerSshAddress.make("dev@box"),
                linkedAt: DateTime.makeUnsafe(0),
                expiresAt: DateTime.makeUnsafe(1),
                lastReachedAt: null,
              },
              url: "http://127.0.0.1:4000",
              token: "fixture",
              capabilities: { repositoryIdentity: true },
            }),
          recordOutcome: () => Effect.void,
          recordExpiry: () => Effect.void,
          ...links,
        }),
      ),
    ),
  );
  return Context.get(context, PeerMcpClient.PeerMcpClient).call({
    environmentId: node,
    tool: "probe",
    arguments: {},
    limits: { runtimeMode: "approval-required", interactionMode: "plan" },
    success: Result,
  });
});

const probeResult = JSON.stringify({
  result: { content: [{ type: "text", text: '{"modes":"approval-required/plan"}' }] },
});

it.effect("renews a missing peer session once and reuses its replacement", () =>
  Effect.gen(function* () {
    const sessionHeaders: Array<string | undefined> = [];
    const statuses = [200, 202, 404, 200, 202, 200, 200];
    const outcomes: Array<PeerLinkError | null> = [];
    const expiries: Array<string> = [];
    const http = HttpClient.make((request) =>
      Effect.sync(() => {
        const index = sessionHeaders.length;
        sessionHeaders.push(request.headers["mcp-session-id"]);
        const status = statuses[index];
        if (status === undefined) throw new Error("Unexpected retry");
        return HttpClientResponse.fromWeb(
          request,
          new Response(index >= 5 ? probeResult : "", {
            status,
            headers:
              index === 0
                ? {
                    "mcp-session-id": "old",
                    [McpInvocationContext.LINK_EXPIRES_AT_HEADER]: "1970-01-02T00:00:00.000Z",
                  }
                : index === 3
                  ? { "mcp-session-id": "renewed" }
                  : {},
          }),
        );
      }),
    );
    const probe = yield* probeThrough(http, {
      recordOutcome: (_, outcome) => Effect.sync(() => outcomes.push(outcome.error)),
      recordExpiry: (_, expiresAt) =>
        Effect.sync(() => expiries.push(DateTime.formatIso(expiresAt))),
    });
    for (let call = 0; call < 2; call++) {
      expect(yield* probe).toEqual({ modes: "approval-required/plan" });
    }
    expect(outcomes).toEqual([null, null]);
    // Only the handshake answered with an expiry, and it is kept.
    expect(expiries).toEqual(["1970-01-02T00:00:00.000Z"]);
    expect(sessionHeaders).toEqual([
      undefined,
      "old",
      "old",
      undefined,
      "renewed",
      "renewed",
      "renewed",
    ]);
  }),
);

it.effect("bounds the session handshake, not a tool call that waits longer", () =>
  Effect.gen(function* () {
    const arrived = yield* Queue.unbounded<number>();
    const answer = yield* Deferred.make<void>();
    let requests = 0;
    const http = HttpClient.make((request) =>
      Effect.gen(function* () {
        const index = requests++;
        yield* Queue.offer(arrived, index);
        // The first initialize, then the next initialized notification, never answer;
        // the third session's tool call answers late.
        if (index === 0 || index === 2) return yield* Effect.never;
        if (index === 5) yield* Deferred.await(answer);
        return HttpClientResponse.fromWeb(
          request,
          new Response(index === 5 ? probeResult : "", {
            status: index === 4 ? 202 : 200,
            headers: { "mcp-session-id": "session" },
          }),
        );
      }),
    );
    const probe = yield* probeThrough(http);

    for (const requestsBeforeStall of [1, 2]) {
      const stalled = yield* probe.pipe(Effect.flip, Effect.forkScoped);
      yield* Queue.takeN(arrived, requestsBeforeStall);
      yield* TestClock.adjust(Duration.seconds(10));
      expect(yield* Fiber.join(stalled)).toMatchObject({
        code: "orchestration_error",
        message: expect.stringContaining("did not start a session"),
      });
    }

    const waiting = yield* Effect.forkScoped(probe);
    yield* Queue.takeN(arrived, 3);
    yield* TestClock.adjust(Duration.minutes(1));
    yield* Deferred.succeed(answer, undefined);
    expect(yield* Fiber.join(waiting)).toEqual({ modes: "approval-required/plan" });
  }),
);

/** Answers each request in order with a status, or drops the connection for "drop". */
const answering = (answers: ReadonlyArray<number | "drop">) => {
  let requests = 0;
  return HttpClient.make((request) => {
    const answer = answers[requests++];
    if (answer === undefined) return Effect.die("Unexpected retry");
    return answer === "drop"
      ? Effect.fail(
          new HttpClientError.HttpClientError({
            reason: new HttpClientError.TransportError({ request, cause: "ECONNRESET" }),
          }),
        )
      : Effect.succeed(
          HttpClientResponse.fromWeb(
            request,
            new Response("", { status: answer, headers: { "mcp-session-id": "session" } }),
          ),
        );
  });
};

const dropped = expect.objectContaining({ reason: "unreachable" });
const rejected = expect.objectContaining({ reason: "rejected" });

it.effect.each([
  {
    name: "a session that never starts",
    answers: ["drop"],
    says: [/did not start a session/, /The call did not run there/, /Retry once/],
    outcomes: [dropped],
  },
  {
    name: "a server error before the session starts",
    answers: [502],
    says: [/answered HTTP 502/, /The call did not run there/, /Retry once/],
    outcomes: [],
  },
  {
    name: "a reply lost after the tool request left",
    answers: [200, 202, "drop"],
    says: [/dropped before its reply arrived/, /may still have run there/, /Retry a read once/],
    outcomes: [dropped],
  },
  {
    name: "a server error on the tool request",
    answers: [200, 202, 503],
    says: [/answered HTTP 503/, /may still have run there/, /Retry a read once/],
    outcomes: [],
  },
  {
    name: "a session refused twice, before and after the link signed in again",
    answers: [200, 202, 401, 401],
    says: [/no longer takes this one's session/, /The call did not run there/],
    outcomes: [rejected, rejected],
  },
] as const)("tells the agent what failed and whether to retry: $name", (failure) =>
  Effect.gen(function* () {
    const outcomes: Array<PeerLinkError | null> = [];
    const probe = yield* probeThrough(answering(failure.answers), {
      recordOutcome: (_environmentId, outcome) => Effect.sync(() => outcomes.push(outcome.error)),
    });
    const failed = yield* Effect.flip(probe);
    // The code RemoteDelegation follows again.
    expect(failed.code).toBe("orchestration_error");
    for (const said of failure.says) expect(failed.message).toMatch(said);
    expect(outcomes).toEqual(failure.outcomes);
  }),
);
