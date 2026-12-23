import { createPreviewTunnelUrlReader } from "@t3tools/client-runtime/state/previewTunnel";

import { connectionAtomRuntime } from "../connection/runtime";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { environmentSession } from "./session";

/** The environment's tunnel WebSocket URL with a live ticket, or null when unreachable. */
const readPreviewTunnelUrl = createPreviewTunnelUrlReader({
  runtime: connectionAtomRuntime,
  registry: appAtomRegistry,
  preparedConnectionAtom: environmentSession.preparedConnectionValueAtom,
});

/** Answers the desktop's requests for a tunnel URL, one per connection to a forwarded port. */
export function startPortForwardAccess(): void {
  const bridge = window.desktopBridge?.portForwards;
  bridge?.onTunnelAccessRequest(({ requestId, environmentId }) => {
    void readPreviewTunnelUrl(environmentId).then((url) =>
      bridge.resolveTunnelAccess(requestId, url),
    );
  });
}
