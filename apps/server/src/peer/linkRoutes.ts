import * as NodeHttpServerRequest from "@effect/platform-node/NodeHttpServerRequest";
import {
  LinkAuthenticated,
  LinkCaller,
  LinkFailedError,
  LinkHttpApi,
  LinkUnauthorizedError,
} from "@rs3/contracts";
import * as ByteSize from "effect/ByteSize";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { HttpRouter, HttpServerRequest } from "effect/http";
import * as HttpIncomingMessage from "effect/http/HttpIncomingMessage";
import * as HttpApiBuilder from "effect/http-api/HttpApiBuilder";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as NodeGroup from "./NodeGroup.ts";
import * as NodeLoads from "./NodeLoads.ts";
import * as PeerLinks from "./PeerLinks.ts";
import * as SharedProjects from "./SharedProjects.ts";
import * as ThreadHandoff from "./handoff/ThreadHandoff.ts";

/**
 * The session of a link is accepted on `/mcp` and here, nowhere else. These are routes and not MCP
 * tools so that no agent's tool list can hold them: thread credentials never authenticate here.
 */
const layerAuthenticated = Layer.effect(
  LinkAuthenticated,
  Effect.gen(function* () {
    const links = yield* PeerLinks.PeerLinks;
    return (httpEffect) =>
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        // A browser never holds a link's token; refuse one before reading credentials, as `/mcp` does.
        if (request.headers.origin !== undefined) {
          return yield* new LinkUnauthorizedError({
            reason: "session",
            message: "These routes do not accept browser requests.",
          });
        }
        const caller = yield* links.authenticate(request);
        return yield* Effect.provideService(httpEffect, LinkCaller, caller);
      });
  }),
);

const layerProof = HttpApiBuilder.group(
  LinkHttpApi,
  "proof",
  Effect.fnUntraced(function* (handlers) {
    const auth = yield* EnvironmentAuth.EnvironmentAuth;
    return handlers.handle("prove", ({ query, request }) =>
      Effect.gen(function* () {
        // The port this very request reached, not the configured one.
        const port = NodeHttpServerRequest.toIncomingMessage(request).socket.localPort ?? 0;
        return { proof: yield* auth.proveNodeLink({ ...query, port }) };
      }).pipe(
        Effect.catch((cause) =>
          Effect.logError("Could not answer another node's challenge", { cause }).pipe(
            Effect.andThen(Effect.fail(new LinkFailedError({ message: "No proof is available." }))),
          ),
        ),
      ),
    );
  }),
);

const layerGroup = HttpApiBuilder.group(
  LinkHttpApi,
  "group",
  Effect.fnUntraced(function* (handlers) {
    const group = yield* NodeGroup.NodeGroup;
    return handlers
      .handle("read", () => group.report)
      .handle("update", ({ payload, query }) =>
        Effect.flatMap(LinkCaller, (caller) =>
          group.receive(caller, payload, { adding: query.adding === "yes" }),
        ),
      );
  }),
);

const layerProjects = HttpApiBuilder.group(
  LinkHttpApi,
  "projects",
  Effect.fnUntraced(function* (handlers) {
    const projects = yield* SharedProjects.SharedProjects;
    return handlers
      .handle("offer", ({ payload }) => projects.receiveOffer(payload))
      .handle("remove", ({ payload }) => projects.receiveRemovals(payload))
      .handle("findFolder", ({ payload }) => projects.receiveFind(payload.probe));
  }),
);

const layerLoad = HttpApiBuilder.group(
  LinkHttpApi,
  "load",
  Effect.fnUntraced(function* (handlers) {
    const loads = yield* NodeLoads.NodeLoads;
    return handlers.handle("read", ({ payload }) => loads.own(payload));
  }),
);

const layerMoves = HttpApiBuilder.group(
  LinkHttpApi,
  "moves",
  Effect.fnUntraced(function* (handlers) {
    const moves = yield* ThreadHandoff.ThreadHandoff;
    return handlers
      .handle("file", ({ params, payload }) =>
        Effect.flatMap(LinkCaller, (caller) => moves.receiveFile(caller, params, payload)),
      )
      .handle("import", ({ payload }) =>
        Effect.flatMap(LinkCaller, (caller) => moves.receiveImport(caller, payload)),
      )
      .handle("status", ({ params }) =>
        Effect.flatMap(LinkCaller, (caller) => moves.receiveStatus(caller, params.handoffId)),
      )
      .handle("giveBack", ({ params }) =>
        Effect.flatMap(LinkCaller, (caller) => moves.receiveGiveBack(caller, params.handoffId)),
      );
  }),
);

// A moved thread's messages come as one JSON body; the limit of the other API routes is too small.
const LINK_MAX_BODY_BYTES = 64 * 1024 * 1024;
const layerBodyLimit = HttpRouter.middleware(
  Effect.provideService(HttpIncomingMessage.MaxBodySize, ByteSize.bytes(LINK_MAX_BODY_BYTES)),
).layer;

/** `/api/links/`: what the nodes of a group ask each other. See `LinkHttpApi`. */
export const layer = HttpApiBuilder.layer(LinkHttpApi).pipe(
  Layer.provide([layerProof, layerGroup, layerProjects, layerLoad, layerMoves]),
  Layer.provide(layerAuthenticated),
  Layer.provide(layerBodyLimit),
);
