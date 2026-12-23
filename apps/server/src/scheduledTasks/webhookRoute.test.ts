import * as PlatformNodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { describe, expect, it } from "@effect/vitest";

import * as Clock from "effect/Clock";
import * as Context from "effect/Context";

import * as Effect from "effect/Effect";

import * as Layer from "effect/Layer";
import * as Etag from "effect/http/Etag";
import * as HttpPlatform from "effect/http/HttpPlatform";
import * as HttpRouter from "effect/http/HttpRouter";
import * as HttpApi from "effect/http-api/HttpApi";
import * as HttpApiBuilder from "effect/http-api/HttpApiBuilder";

import {
  EnvironmentHttpApi,
  ScheduledTaskWebhookDeliveryId,
  ScheduledTaskError,
} from "@rs3/contracts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as ServerSettings from "../serverSettings.ts";
import { makeScheduledTaskServiceLayer } from "../../testkit/ScheduledTaskHarness.ts";
import {
  ScheduledTaskService,
  type WebhookTriggerRequest,
  type WebhookTriggerResult,
} from "./ScheduledTaskService.ts";
import { WEBHOOK_MAX_BODY_BYTES } from "./webhookRoute.ts";
import * as WebhookRoute from "./webhookRoute.ts";

class WebhookTestApi extends HttpApi.make("environment").add(EnvironmentHttpApi.groups.webhooks) {}

const makeWebhookRouteHarness = (
  trigger: (
    request: WebhookTriggerRequest,
  ) => Effect.Effect<WebhookTriggerResult, ScheduledTaskError>,
) =>
  Effect.gen(function* () {
    const clock = yield* Clock.Clock;
    const layerNode = Layer.mergeAll(
      NodeServices.layer,
      PlatformNodeCrypto.layer,
      PlatformNodeCrypto.layerSignature,
    );
    const layerConfig = ServerConfig.layerTest("/repo", {
      prefix: "rs3-webhook-route-",
    }).pipe(Layer.provide(layerNode));
    const layerSecretStore = ServerSecretStore.layer.pipe(
      Layer.provide(layerConfig),
      Layer.provide(layerNode),
    );
    const layerEnvironment = ServerEnvironment.layer.pipe(
      Layer.provide(
        Layer.mergeAll(layerConfig, layerSecretStore, ServerSettings.layerTest(), layerNode),
      ),
    );
    const layerObservedScheduledTasks = Layer.effect(
      ScheduledTaskService,
      Effect.map(Effect.service(ScheduledTaskService), (real) =>
        ScheduledTaskService.of({
          ...real,
          triggerWebhook: trigger,
        }),
      ),
    ).pipe(Layer.provide(makeScheduledTaskServiceLayer()));

    const seedContext = yield* Layer.build(Layer.mergeAll(layerSecretStore, layerEnvironment)).pipe(
      Effect.orDie,
    );
    const secretStore = Context.get(seedContext, ServerSecretStore.ServerSecretStore);
    const env = Context.get(seedContext, ServerEnvironment.ServerEnvironment);
    const environmentId = yield* env.getEnvironmentId;
    const routes = HttpApiBuilder.layer(WebhookTestApi).pipe(
      Layer.provide(WebhookRoute.layer),
      Layer.provide(layerObservedScheduledTasks),
      Layer.provide(Layer.succeed(ServerSecretStore.ServerSecretStore, secretStore)),
      Layer.provide(Layer.succeed(ServerEnvironment.ServerEnvironment, env)),
      Layer.provide(
        HttpPlatform.layer.pipe(
          Layer.provideMerge(NodeServices.layer),
          Layer.provideMerge(Etag.layerWeak),
        ),
      ),
      Layer.provide(layerNode),
      Layer.provideMerge(Layer.succeed(Clock.Clock, clock)),
    );
    const { handler, dispose } = HttpRouter.toWebHandler(routes, { disableLogger: true });
    yield* Effect.addFinalizer(() => Effect.promise(dispose));
    return { handler, environmentId };
  });

const post = (
  path: string,
  body: string | Uint8Array<ArrayBuffer>,
  headers: Record<string, string> = {},
) => new Request(`http://env.local${path}`, { method: "POST", body, headers });

describe("webhook route", () => {
  it.effect("keeps a browser's session cookie out of the request a task reads", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const received: Array<WebhookTriggerRequest> = [];
        const { handler } = yield* makeWebhookRouteHarness((request) => {
          received.push(request);
          return Effect.succeed({
            _tag: "accepted",
            deliveryId: ScheduledTaskWebhookDeliveryId.make("delivery:1"),
            outcome: "accepted",
          });
        });
        const response = yield* Effect.promise(() =>
          handler(
            new Request("http://env.local/api/hooks/id/tok", {
              headers: { Cookie: "rs3_session=session-secret", "x-github-event": "push" },
            }),
          ),
        );
        expect(response.status).toBe(202);
        expect(received[0]?.headers).not.toHaveProperty("cookie");
        expect(received[0]?.headers["x-github-event"]).toBe("push");
      }),
    ),
  );

  it.effect("rejects oversized bodies and malformed paths before reaching the service", () =>
    Effect.scoped(
      Effect.gen(function* () {
        let calls = 0;
        const { handler } = yield* makeWebhookRouteHarness(() => {
          calls += 1;
          return Effect.succeed({ _tag: "not_found" });
        });
        const big = new Uint8Array(WEBHOOK_MAX_BODY_BYTES + 1);
        expect((yield* Effect.promise(() => handler(post("/api/hooks/id/tok", big)))).status).toBe(
          413,
        );
        expect((yield* Effect.promise(() => handler(post("/api/hooks/id", "{}")))).status).toBe(
          404,
        );
        expect(
          (yield* Effect.promise(() => handler(post("/api/hooks/id/tok/extra", "{}")))).status,
        ).toBe(404);
        expect(
          (yield* Effect.promise(() => handler(post("/api/hooks/%E0/tok", "{}")))).status,
        ).toBe(404);
        const chunked = new ReadableStream<Uint8Array>({
          start(controller) {
            for (let sent = 0; sent <= WEBHOOK_MAX_BODY_BYTES; sent += 64 * 1024) {
              controller.enqueue(new Uint8Array(64 * 1024));
            }
            controller.close();
          },
        });
        const streamed = yield* Effect.promise(() =>
          handler(
            new Request("http://env.local/api/hooks/id/tok", {
              method: "POST",
              body: chunked,
              // Node's fetch needs duplex for streamed bodies.
              duplex: "half",
            }),
          ),
        );
        expect(streamed.status).toBe(413);
        expect(calls).toBe(0);
      }),
    ),
  );
});
