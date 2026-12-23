import { EnvironmentId } from "@t3tools/contracts";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { needsForwardForLoopback, resolveReachableUrl } from "./environmentUrl";

const readPreparedConnection = vi.hoisted(() => vi.fn());
const env = vi.hoisted(() => ({ isElectron: false }));

vi.mock("~/state/session", () => ({ readPreparedConnection }));
vi.mock("~/env", () => env);

const environmentId = EnvironmentId.make("environment-1");
const resolve = (url: string) => resolveReachableUrl(environmentId, url);

describe("resolveReachableUrl", () => {
  beforeEach(() => {
    readPreparedConnection.mockReset();
    env.isElectron = false;
  });

  it("leaves addresses that are not the environment's loopback alone", () => {
    expect(resolve("https://example.com/docs?x=1#top")).toBe("https://example.com/docs?x=1#top");
  });

  it("refuses a localhost URL the client has no route to", () => {
    readPreparedConnection.mockReturnValue({ httpBaseUrl: "https://remote.example.com" });
    expect(() => resolve("http://localhost:3000/docs")).toThrow();
    expect(() => resolve("http://[::]:8000/")).toThrow();
    readPreparedConnection.mockReturnValue(undefined);
    expect(() => resolve("http://localhost:3000/docs")).toThrow();
  });

  it("maps loopback and wildcard hosts onto a remote environment's private address", () => {
    readPreparedConnection.mockReturnValue({ httpBaseUrl: "http://192.168.1.25:3773" });
    expect(resolve("http://localhost:3000/docs?x=1#top")).toBe(
      "http://192.168.1.25:3000/docs?x=1#top",
    );
    expect(resolve("http://[::]:8000/")).toBe("http://192.168.1.25:8000/");
  });

  it("keeps an explicit loopback host when the web client reaches the environment on loopback", () => {
    readPreparedConnection.mockReturnValue({ httpBaseUrl: "http://127.0.0.1:3773" });
    expect(resolve("http://127.0.0.1:8081/config?q=1#top")).toBe(
      "http://127.0.0.1:8081/config?q=1#top",
    );
    expect(resolve("http://[::1]:8081/config")).toBe("http://[::1]:8081/config");
    expect(resolve("http://0.0.0.0:8081/config")).toBe("http://localhost:8081/config");
  });

  it("keeps localhost for servers on the desktop's own WSL or primary backend", () => {
    // WSL NAT advertises a distro IP, but loopback-bound servers only answer on localhost.
    env.isElectron = true;
    for (const target of [
      { _tag: "BearerConnectionTarget", connectionId: "local:wsl:Ubuntu" },
      { _tag: "PrimaryConnectionTarget" },
    ] as const) {
      readPreparedConnection.mockReturnValue({ httpBaseUrl: "http://172.24.66.27:3773", target });
      expect(resolve("http://localhost:3001/")).toBe("http://localhost:3001/");
      expect(needsForwardForLoopback(target as never)).toBe(false);
    }
    const saved = { _tag: "BearerConnectionTarget", connectionId: "saved:remote" } as const;
    readPreparedConnection.mockReturnValue({
      httpBaseUrl: "http://192.168.1.25:3773",
      target: saved,
    });
    expect(resolve("http://localhost:3001/")).toBe("http://192.168.1.25:3001/");
    expect(needsForwardForLoopback(saved as never)).toBe(true);
    readPreparedConnection.mockReturnValue({
      httpBaseUrl: "http://127.0.0.1:43123",
      target: { _tag: "SshConnectionTarget" },
    });
    expect(resolve("http://[::1]:8081/config")).toBe("http://localhost:8081/config");
  });
});
