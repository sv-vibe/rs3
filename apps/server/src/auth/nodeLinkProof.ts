import * as Effect from "effect/Effect";

import * as PayloadSigner from "./PayloadSigner.ts";

/**
 * What a server answers to `challenge`, with the key it gave the other node over SSH. The port ties
 * the answer to the server that listens there: another program on an old port of this server cannot
 * have its challenge answered by asking the real one.
 */
export const nodeLinkProof = Effect.fn("nodeLinkProof")(function* (
  proofKey: string,
  input: { readonly port: number; readonly challenge: string },
) {
  const signer = yield* PayloadSigner.fromSecret(new TextEncoder().encode(proofKey));
  return yield* signer.sign(`rs3-node-link:${input.port}:${input.challenge}`);
});
