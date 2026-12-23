import { SourceControlProviderKind } from "@t3tools/contracts";
import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as TestClock from "effect/testing/TestClock";

import * as SourceControlRateLimit from "./SourceControlRateLimit.ts";

const gitlab = { provider: SourceControlProviderKind.make("gitlab"), host: "gitlab.com" };

it("parses Retry-After seconds and HTTP dates", () => {
  assert.equal(SourceControlRateLimit.retryAtFromHeader("120", 1_000), 121_000);
  assert.equal(
    SourceControlRateLimit.retryAtFromHeader("Thu, 01 Jan 1970 00:02:01 GMT", 1_000),
    121_000,
  );
  assert.isUndefined(SourceControlRateLimit.retryAtFromHeader("0", 1_000));
  assert.isUndefined(SourceControlRateLimit.retryAtFromHeader("later", 1_000));
});

it.effect("lets an interactive request through without clearing an active pause", () =>
  Effect.gen(function* () {
    yield* TestClock.setTime(1_000);
    const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
    const lease = yield* limits.check(gitlab);
    yield* limits.recordRateLimit({ ...gitlab, lease, retryAt: 121_000 });

    const interactiveLease = yield* limits.check(gitlab, { allowPaused: true });
    yield* limits.recordSuccess({ ...gitlab, lease: interactiveLease });

    assert.equal(interactiveLease, 1);
    const paused = yield* Effect.flip(limits.check(gitlab));
    assert.equal(paused.retryAt, 121_000);
    assert.equal(
      paused.detail,
      "gitlab requests to gitlab.com are paused due to a rate limit. Retry at 1970-01-01T00:02:01.000Z.",
    );

    yield* limits.recordRateLimit({ ...gitlab, lease: interactiveLease, retryAt: 61_000 });
    assert.equal((yield* Effect.flip(limits.check(gitlab))).retryAt, 121_000);
  }).pipe(Effect.provide(SourceControlRateLimit.layer)),
);

it.effect("does not let an older success clear a concurrent pause", () =>
  Effect.gen(function* () {
    const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
    const firstLease = yield* limits.check(gitlab);
    const concurrentLease = yield* limits.check(gitlab);

    yield* limits.recordRateLimit({ ...gitlab, lease: firstLease });
    yield* limits.recordSuccess({ ...gitlab, lease: concurrentLease });

    assert.equal((yield* Effect.flip(limits.check(gitlab))).retryAt, 30_000);
  }).pipe(Effect.provide(SourceControlRateLimit.layer)),
);
