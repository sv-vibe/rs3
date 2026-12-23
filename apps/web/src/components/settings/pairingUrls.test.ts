import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { resolveDesktopPairingUrl } from "./pairingUrls";

describe("settings pairing URL helpers", () => {
  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it("uses direct backend pairing URLs for HTTP endpoints", () => {
    expect(resolveDesktopPairingUrl("http://192.168.1.44:4773", "PAIRCODE")).toBe(
      "http://192.168.1.44:4773/pair#token=PAIRCODE",
    );
  });
});
