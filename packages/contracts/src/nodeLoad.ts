import * as Schema from "effect/Schema";

import {
  EnvironmentId,
  NonNegativeInt,
  PositiveInt,
  TrimmedNonEmptyString,
} from "./baseSchemas.ts";
import { PeerLinkFailureReason } from "./peerLink.ts";
import { HostResourcesSnapshot } from "./resourceTelemetry.ts";

/** How often a node in a group samples its load, and how long it keeps the samples in memory. */
export const NODE_LOAD_INTERVAL_MS = 15_000;
export const NODE_LOAD_HISTORY_MS = 60 * 60 * 1_000;

const Percent = Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 100 }));

/** One moment. Whole percents, since an hour of these goes over the wire. */
export const NodeLoadSample = Schema.Struct({
  /** How long before the answer it was taken, by the node's own clock. */
  ageMs: NonNegativeInt,
  cpu: Schema.NullOr(Percent),
  memory: Percent,
  /** Per GPU, in the order of `now.gpus`: its load and its memory in use. */
  gpus: Schema.Array(Schema.Tuple([Schema.NullOr(Percent), Schema.NullOr(Percent)])),
});
export type NodeLoadSample = typeof NodeLoadSample.Type;

/** Names the last sample a client holds from one node. Opaque; it ends with the node's process. */
export const NodeLoadCursor = TrimmedNonEmptyString.check(Schema.isMaxLength(128));
export type NodeLoadCursor = typeof NodeLoadCursor.Type;

export const NodeLoad = Schema.Struct({
  /** The latest sample in full, with the GPUs' names, memory and users. */
  now: HostResourcesSnapshot,
  nowAgeMs: NonNegativeInt,
  runningThreads: NonNegativeInt,
  /** Averages over the last 15 minutes, or over what there is. */
  average: Schema.Struct({
    minutes: Schema.Finite,
    cpu: Schema.NullOr(Percent),
    memory: Percent,
    gpus: Schema.Array(Schema.NullOr(Percent)),
  }),
  /** Oldest first. Empty unless history was asked for. */
  samples: Schema.Array(NodeLoadSample),
  /** `samples` follow the cursor that was sent; false means they replace what the client holds. */
  continues: Schema.Boolean,
  cursor: NodeLoadCursor,
});
export type NodeLoad = typeof NodeLoad.Type;

/** What a node is asked over its link, and what a client asks per node. */
export const NodeLoadRequest = Schema.Struct({
  /** Off for an agent, which gets the averages. */
  history: Schema.Boolean,
  after: Schema.optionalKey(NodeLoadCursor),
});
export type NodeLoadRequest = typeof NodeLoadRequest.Type;

export const NodeLoadsReadInput = Schema.Struct({
  /** Every node of the group when absent. */
  environmentIds: Schema.optionalKey(Schema.Array(EnvironmentId)),
  history: Schema.Boolean,
  /** The cursor last received from each node. */
  after: Schema.Record(EnvironmentId, NodeLoadCursor),
});
export type NodeLoadsReadInput = typeof NodeLoadsReadInput.Type;

/** One node's answer. A read sends each as it arrives, so a node that is away delays no other. */
export const NodeLoadReading = Schema.Struct({
  environmentId: EnvironmentId,
  label: Schema.String,
  /** How many nodes this read sends in all. */
  nodeCount: PositiveInt,
  result: Schema.Union([
    Schema.Struct({ status: Schema.Literal("ok"), load: NodeLoad }),
    Schema.Struct({
      status: Schema.Literal("unreachable"),
      reason: PeerLinkFailureReason,
      message: Schema.String,
    }),
  ]),
});
export type NodeLoadReading = typeof NodeLoadReading.Type;

export class NodeLoadsReadError extends Schema.TaggedError<NodeLoadsReadError>()(
  "NodeLoadsReadError",
  {
    reason: Schema.Literals(["no_group", "failed"]),
    message: Schema.String,
    cause: Schema.optionalKey(Schema.Defect()),
  },
) {}
