import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { IssueTrackerKind, SourceControlProviderKind } from "@t3tools/contracts";
import { type IssueTrackerApi } from "@t3tools/source-control-core/server/IssueTracker";

import * as BuiltInDrivers from "../sourceControl/builtInDrivers.ts";

export class IssueTrackerRegistry extends Context.Service<
  IssueTrackerRegistry,
  {
    /** Null for a kind with no implementation, which the service reports as unsupported. */
    readonly get: (kind: IssueTrackerKind) => Effect.Effect<IssueTrackerApi | null>;
  }
>()("t3/issue/IssueTrackerRegistry") {}

/** Exported for tests, which stand a registry up from trackers they supply themselves. */
export function fromTrackers(
  trackers: ReadonlyArray<IssueTrackerApi>,
): IssueTrackerRegistry["Service"] {
  const byKind = new Map(trackers.map((tracker) => [tracker.kind, tracker]));
  return {
    get: (kind) => Effect.succeed(byKind.get(kind) ?? null),
  };
}
export const layer = Layer.effect(
  IssueTrackerRegistry,
  Effect.gen(function* () {
    const drivers = yield* BuiltInDrivers.SourceControlDrivers;
    return IssueTrackerRegistry.of({
      get: Effect.fn("IssueTrackerRegistry.get")(function* (kind) {
        const instance = yield* drivers.get(SourceControlProviderKind.make(kind));
        return instance?.issues ?? null;
      }),
    });
  }),
).pipe(Layer.provide(BuiltInDrivers.layer));
