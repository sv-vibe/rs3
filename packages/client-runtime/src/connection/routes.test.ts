import { EnvironmentId } from "@t3tools/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Option from "effect/Option";

import {
  BearerConnectionProfile,
  type ConnectionCatalogEntry,
  type ConnectionRoute,
} from "./catalog.ts";
import { pullRequestRoutingConnectionKey } from "./pullRequestRoutingPermissions.ts";
import { BearerConnectionTarget } from "./model.ts";
import {
  connectionRouteId,
  connectionRouteKind,
  credentialConnectionId,
  insertRoute,
  entryWithRoutes,
  mergeLearnedRoutes,
  isDirectUploadConnection,
  routeKeepsItsHost,
  routesAfterRemoving,
  sendsTokenInClear,
  upsertRoute,
  usableRoutes,
} from "./routes.ts";

const ENVIRONMENT_ID = EnvironmentId.make("environment-1");

function direct(id: string, httpBaseUrl: string): ConnectionRoute {
  return {
    target: new BearerConnectionTarget({
      environmentId: ENVIRONMENT_ID,
      label: "Desk",
      connectionId: id,
    }),
    profile: Option.some(
      new BearerConnectionProfile({
        connectionId: id,
        environmentId: ENVIRONMENT_ID,
        label: "Desk",
        httpBaseUrl,
        wsBaseUrl: httpBaseUrl.replace(/^http/, "ws"),
      }),
    ),
  };
}

const SECONDARY = direct("secondary", "http://10.0.0.7:3773/");
const LAN = direct("lan", "http://192.168.1.10:3773/");
const HTTPS = direct("https", "https://desk.vpn.example.com/");
const PUBLIC = direct("public", "https://desk.example.com/");

function learned(id: string, httpBaseUrl: string): ConnectionRoute {
  const route = direct(id, httpBaseUrl);
  const profile = Option.getOrThrow(route.profile) as BearerConnectionProfile;
  return {
    target: route.target,
    profile: Option.some(new BearerConnectionProfile({ ...profile, learned: true })),
  };
}

describe("connection routes", () => {
  it("knows which addresses reach the same machine on every network", () => {
    const sharedIp = direct("ts-ip", "http://100.101.102.103:3773/");
    expect(routeKeepsItsHost(PUBLIC)).toBe(true);
    expect(routeKeepsItsHost(direct("ts-tls", "https://desk.vpn.example.com/"))).toBe(true);
    expect(routeKeepsItsHost(direct("lo", "http://127.0.0.1:3773/"))).toBe(true);
    expect(routeKeepsItsHost(direct("ts", "http://desk.vpn.example.com:3773/"))).toBe(false);
    expect(routeKeepsItsHost(sharedIp)).toBe(false);
    expect(routeKeepsItsHost(LAN)).toBe(false);
    expect(routeKeepsItsHost(direct("http", "http://desk.example.com/"))).toBe(false);
  });

  it("takes large uploads on direct loopback, LAN and VPN routes", () => {
    const connection = (route: ConnectionRoute, httpBaseUrl: string) => ({
      target: route.target,
      httpBaseUrl,
    });
    const direct = (httpBaseUrl: string) => isDirectUploadConnection(connection(LAN, httpBaseUrl));
    expect(direct("http://127.0.0.1:3773/")).toBe(true);
    expect(direct("http://100.101.102.103:3773/")).toBe(true);
    expect(direct("http://192.168.1.10:3773/")).toBe(true);
    expect(direct("http://desk:3773/")).toBe(true);
    expect(direct("https://desk.example.com/")).toBe(false);
    expect(isDirectUploadConnection(null)).toBe(false);
  });

  it("places a new route after faster kinds", () => {
    expect(insertRoute([HTTPS], LAN)).toEqual([LAN, HTTPS]);
    const nas = direct("nas", "http://nas.lan:3773/");
    expect(insertRoute([HTTPS], nas)).toEqual([nas, HTTPS]);
  });

  it("puts a newly paired route ahead of saved routes of the same kind", () => {
    const pasted = direct("lan-2", "http://192.168.1.11:3773/");
    expect(upsertRoute([LAN, HTTPS], pasted)).toEqual([pasted, LAN, HTTPS]);
  });
});

describe("learned routes", () => {
  const directOnly: ConnectionCatalogEntry = {
    target: SECONDARY.target,
    profile: SECONDARY.profile,
    enabled: true,
  };
  const ids = (routes: ReadonlyArray<ConnectionRoute> | null) =>
    routes?.map((route) => connectionRouteId(route.target)) ?? null;
  const profileOf = (route: ConnectionRoute) => Option.getOrThrow(route.profile);

  it("replaces a learned LAN address when the server reports a new one", () => {
    const first = mergeLearnedRoutes({
      entry: directOnly,
      activeRoute: SECONDARY,
      reported: [{ httpBaseUrl: "http://192.168.1.10:3773/" }],
      allowInsecure: true,
    })!;
    const entry: ConnectionCatalogEntry = {
      ...directOnly,
      target: first[0]!.target,
      profile: first[0]!.profile,
      alternateRoutes: first.slice(1),
    };
    const moved = mergeLearnedRoutes({
      entry,
      activeRoute: SECONDARY,
      reported: [{ httpBaseUrl: "http://10.0.0.42:3773/" }],
      allowInsecure: true,
    });
    expect(ids(moved)).toEqual([
      "secondary",
      `learned:${ENVIRONMENT_ID}:http://10.0.0.42:3773@secondary`,
    ]);
  });

  it("leaves user routes alone and does not learn an address already saved", () => {
    const entry: ConnectionCatalogEntry = {
      target: LAN.target,
      profile: LAN.profile,
      alternateRoutes: [SECONDARY],
      enabled: true,
    };
    expect(
      mergeLearnedRoutes({
        entry,
        activeRoute: SECONDARY,
        reported: [{ httpBaseUrl: "http://192.168.1.10:3773" }],
        allowInsecure: true,
      }),
    ).toBeNull();
    expect(
      mergeLearnedRoutes({ entry, activeRoute: SECONDARY, reported: [], allowInsecure: true }),
    ).toBeNull();
  });

  it("borrows the paired token when learned over a bearer route", () => {
    const entry: ConnectionCatalogEntry = {
      ...directOnly,
      target: LAN.target,
      profile: LAN.profile,
    };
    const routes = mergeLearnedRoutes({
      entry,
      activeRoute: LAN,
      reported: [{ httpBaseUrl: "https://desk.vpn.example.com/" }],
      allowInsecure: true,
    })!;
    const learned = routes.find((route) => connectionRouteKind(route) === "public")!;
    expect(profileOf(learned)).not.toHaveProperty("authorization");
    expect(credentialConnectionId(connectionRouteId(learned.target))).toBe("lan");
  });

  it("keeps a token paired over HTTPS off plain HTTP addresses", () => {
    const entry = entryWithRoutes(directOnly, [PUBLIC]);
    const routes = mergeLearnedRoutes({
      entry,
      activeRoute: PUBLIC,
      reported: [
        { kind: "lan", httpBaseUrl: "http://192.168.1.10:3773/" },
        { kind: "lan", httpBaseUrl: "https://desk.vpn.example.com/" },
      ],
      allowInsecure: true,
    });
    expect(ids(routes)).toEqual([
      "public",
      `learned:${ENVIRONMENT_ID}:https://desk.vpn.example.com@public`,
    ]);
  });

  it("keeps a legacy private-network token on its original route", () => {
    const saved = direct("legacy", "http://desk.example.com:3773/");
    const profile = Option.getOrThrow(saved.profile) as BearerConnectionProfile;
    const legacy = {
      target: saved.target,
      profile: Option.some(new BearerConnectionProfile({ ...profile, network: "tailscale" })),
    };
    expect(
      mergeLearnedRoutes({
        entry: entryWithRoutes(directOnly, [legacy]),
        activeRoute: legacy,
        reported: [{ kind: "lan", httpBaseUrl: "http://192.168.1.10:3773/" }],
        allowInsecure: true,
      }),
    ).toBeNull();
  });

  it("drops a stale plain HTTP route borrowing an HTTPS-paired token while another route is active", () => {
    const lanOrigin = "http://10.0.0.42:3773";
    const stale = learned(`learned:${ENVIRONMENT_ID}:${lanOrigin}@public`, `${lanOrigin}/`);
    const entry = entryWithRoutes(directOnly, [stale, PUBLIC, SECONDARY]);
    expect(sendsTokenInClear([stale, PUBLIC, SECONDARY], stale)).toBe(true);
    expect(ids(usableRoutes(entry))).toEqual(["public", "secondary"]);
    const routes = mergeLearnedRoutes({
      entry,
      activeRoute: SECONDARY,
      reported: [{ kind: "lan", httpBaseUrl: `${lanOrigin}/` }],
      allowInsecure: true,
    });
    expect(ids(routes)).toEqual([
      `learned:${ENVIRONMENT_ID}:${lanOrigin}@secondary`,
      "public",
      "secondary",
    ]);
  });

  it("learns plain HTTP LAN addresses over a token paired over plain HTTP", () => {
    const entry = entryWithRoutes(directOnly, [LAN]);
    const routes = mergeLearnedRoutes({
      entry,
      activeRoute: LAN,
      reported: [{ kind: "lan", httpBaseUrl: "http://10.0.0.42:3773/" }],
      allowInsecure: true,
    });
    expect(ids(routes)).toEqual(["lan", `learned:${ENVIRONMENT_ID}:http://10.0.0.42:3773@lan`]);
  });

  it("skips plain HTTP from an HTTPS page and never learns loopback", () => {
    expect(
      mergeLearnedRoutes({
        entry: directOnly,
        activeRoute: SECONDARY,
        reported: [
          { httpBaseUrl: "http://192.168.1.10:3773/" },
          { httpBaseUrl: "http://127.0.0.1:3773/" },
        ],
        allowInsecure: false,
      }),
    ).toBeNull();
  });

  it("removes learned routes along with the route whose credential they borrow", () => {
    const paired: ConnectionCatalogEntry = {
      ...directOnly,
      target: LAN.target,
      profile: LAN.profile,
      alternateRoutes: [SECONDARY],
    };
    const overLan = mergeLearnedRoutes({
      entry: paired,
      activeRoute: LAN,
      reported: [{ httpBaseUrl: "https://desk.vpn.example.com/" }],
      allowInsecure: true,
    })!;
    expect(ids(routesAfterRemoving(overLan, "lan"))).toEqual(["secondary"]);
    expect(ids(routesAfterRemoving(overLan, "secondary"))).toHaveLength(2);
  });

  it("keeps pull request routing trust when a route is learned", () => {
    const learned = mergeLearnedRoutes({
      entry: directOnly,
      activeRoute: SECONDARY,
      reported: [{ httpBaseUrl: "http://192.168.1.10:3773/" }],
      allowInsecure: true,
    })!;
    const withLearned: ConnectionCatalogEntry = {
      ...directOnly,
      target: learned[0]!.target,
      profile: learned[0]!.profile,
      alternateRoutes: learned.slice(1),
    };
    expect(pullRequestRoutingConnectionKey(withLearned)).toBe(
      pullRequestRoutingConnectionKey(directOnly),
    );
  });
});
