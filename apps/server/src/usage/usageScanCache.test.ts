import { describe, expect, it } from "@effect/vitest";

import {
  decodeScanCache,
  makeScanCacheWriter,
  scanCacheBase,
  type CachedFile,
  type ScanCache,
} from "./usageScanCache.ts";
import type { UsageRecord } from "@t3tools/provider-core/server/usage";

import { TEST_FORMAT_MAP } from "./usageTestFormats.ts";

const parse = (parts: Iterable<string>) => JSON.parse([...parts].join(""));

function record(overrides: Partial<UsageRecord> = {}): UsageRecord {
  return {
    provider: "opencode",
    timestampMs: 1_786_000_000_000,
    model: "claude-fable-5",
    sessionId: "session-a",
    totals: {
      uncachedInputTokens: 2,
      cachedInputTokens: 1000,
      cacheCreationTokens: 10,
      outputTokens: 50,
      reasoningTokens: 0,
    },
    dedupeKey: "msg_1:",
    ...overrides,
  };
}

function position(overrides: Partial<CachedFile["position"]> = {}): CachedFile["position"] {
  return {
    resumeOffset: 120,
    guardLength: 64,
    guardHash: 0xdeadbeef,
    state: null,
    ...overrides,
  };
}

function cacheWith(entries: readonly [string, number, readonly UsageRecord[]][]): ScanCache {
  const cache: ScanCache = new Map();
  for (const [path, mtimeMs, records] of entries) {
    cache.set(path, {
      size: records.length * 10,
      mtimeMs,
      provider: "opencode",
      records,
      tailRecords: [],
      malformedRecords: [],
      position: position(),
    });
  }
  return cache;
}

describe("scan cache round trip", () => {
  it("compacts when removals reach a quarter of the snapshot rows", () => {
    const files = cacheWith([
      ["/small", 100, []],
      ["/large", 100, [record(), record()]],
      ["/kept", 100, Array.from({ length: 11 }, () => record())],
    ]);
    const base = scanCacheBase("base", files);
    files.delete("/small");
    expect(base.changes(files)?.files.size).toBe(0);
    const large = files.get("/large")!;
    files.delete("/large");
    files.set("/new", { ...large });
    files.set("/large", large);
    const delta = base.changes(files);
    expect([...delta!.files.keys()]).toEqual(["/new"]);
    expect(delta!.order).toEqual([
      [2, 2],
      [1, 1],
    ]);
    files.delete("/large");
    expect(base.changes(files)).toBeUndefined();
  });

  it("restores the saved file order and rejects one that does not fit the base", () => {
    const files = cacheWith([
      ["/a", 100, [record(), record()]],
      ["/b", 100, []],
      ["/c", 100, [record(), record()]],
    ]);
    const base = scanCacheBase("base", files);
    const added = cacheWith([["/new", 200, []]]);
    const overlaid = new Map([...files, ...added]);
    const current = new Map([...added, ["/c", files.get("/c")!], ["/a", files.get("/a")!]]);
    const delta = base.changes(current)!;
    const paths = [...delta.files.keys()];
    expect([...base.restoreOrder(overlaid, { ...delta, paths })!]).toEqual([...current]);
    expect(base.changes(overlaid)!.order).toBeUndefined();
    expect(base.restoreOrder(overlaid, { paths, order: [[3, 2]] })).toBeUndefined();
    expect(base.restoreOrder(overlaid, { paths, order: "damaged" })).toBeUndefined();
  });

  it("rewrites only changed entries and still restores the whole cache", () => {
    const write = makeScanCacheWriter();
    const cache = cacheWith([
      ["/a.jsonl", 100, [record()]],
      ["/b.jsonl", 200, [record({ sessionId: "session-b" })]],
    ]);
    cache.set("/b.jsonl", { ...cache.get("/b.jsonl")!, malformedRecords: [1, 2] });
    const sources = { "opencode\u0000/projects": { dir: "/projects", volumeId: "1:2" } };
    expect(decodeScanCache(parse(write(cache, { sources })), TEST_FORMAT_MAP)).toEqual(cache);

    cache.set("/b.jsonl", {
      ...cache.get("/b.jsonl")!,
      size: 30,
      malformedRecords: [1, 2, 3, 4],
      records: [record({ sessionId: "session-c", model: "claude-opus-5-5", dedupeKey: "msg_3:" })],
    });
    const document = parse(write(cache, { sources }));
    expect(decodeScanCache(document, TEST_FORMAT_MAP)).toEqual(cache);
    expect(document.sources).toEqual(sources);
  });

  it("keeps usage saved by a version that stored extra columns per record", () => {
    const cache = cacheWith([["/a.jsonl", 100, [record()]]]);
    const document = parse(makeScanCacheWriter()(cache, {}));
    document.version = 22;
    document.files["/a.jsonl"].r[0].push(1.5, 1, null, "turn-a", 8, 2);
    const restored = decodeScanCache(document, TEST_FORMAT_MAP);
    expect(restored.get("/a.jsonl")?.records).toEqual([record()]);
  });

  it("treats a corrupt or foreign document as an empty cache", () => {
    expect(decodeScanCache(null, TEST_FORMAT_MAP).size).toBe(0);
    expect(decodeScanCache("nonsense", TEST_FORMAT_MAP).size).toBe(0);
    expect(
      decodeScanCache({ version: 999, models: [], sessions: [], files: {} }, TEST_FORMAT_MAP).size,
    ).toBe(0);
  });
});
