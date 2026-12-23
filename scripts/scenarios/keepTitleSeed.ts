/// <reference lib="dom" />

// Keep the app's first-message title visible until the assertion, even with a fast title model.
export function keepTitleSeed() {
  const send = WebSocket.prototype.send;
  WebSocket.prototype.send = function (data) {
    const request = typeof data === "string" ? JSON.parse(data) : null;
    if (request?.tag === "orchestration.launchThread") {
      request.payload.generateTitle = false;
      return send.call(this, JSON.stringify(request));
    }
    return send.call(this, data);
  };
}
