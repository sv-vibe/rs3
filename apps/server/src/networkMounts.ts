// oxlint-disable effecttsgo/node-builtin-import -- an asynchronous lookup would wait for the libuv workers it is there to protect.
import * as NodeFS from "node:fs";
import * as NodeFSP from "node:fs/promises";
import * as NodePath from "node:path";

import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Semaphore from "effect/Semaphore";

const NETWORK_FS_TYPES = new Set([
  "nfs",
  "nfs4",
  "cifs",
  "smb3",
  "ceph",
  "lustre",
  "beegfs",
  "gpfs",
  "afs",
  // Entering one mounts the share behind it.
  "autofs",
  "fuse.sshfs",
  "fuse.glusterfs",
]);
const MOUNTS_TTL_MS = 5_000;
// What Linux follows before it reports ELOOP.
const MAX_LINKS = 40;

/** @public */
export const parseNetworkMounts = (mountInfo: string): ReadonlySet<string> =>
  new Set(
    mountInfo.split("\n").flatMap((line) => {
      const fields = line.split(" ");
      const mount = (fields[4] ?? "").replace(/\\([0-7]{3})/g, (_, octal: string) =>
        String.fromCharCode(Number.parseInt(octal, 8)),
      );
      // With the root on a network, nothing works while it hangs, so there is nothing to protect.
      return mount !== "/" && NETWORK_FS_TYPES.has(fields[fields.indexOf("-", 6) + 1] ?? "")
        ? [mount]
        : [];
    }),
  );

/**
 * Tells whether a path leads onto one of `networks`, also through a symlink. Asks the disk only
 * about the part before the mount, so it answers while the mount hangs.
 * @public
 */
export const makeNetworkLookup = (networks: ReadonlySet<string>) => {
  // The real path of each folder, or null for one on a network mount.
  const folders = new Map<string, string | null>([["/", "/"]]);
  const realPath = (path: string, links: number): string | null => {
    const known = folders.get(path);
    if (known !== undefined) return known;
    const parent = NodePath.dirname(path);
    const realParent = realPath(parent, links);
    folders.set(parent, realParent);
    if (realParent === null) return null;
    const real = NodePath.join(realParent, NodePath.basename(path));
    if (networks.has(real)) return null;
    try {
      return links < MAX_LINKS &&
        NodeFS.lstatSync(real, { throwIfNoEntry: false })?.isSymbolicLink() === true
        ? realPath(NodePath.resolve(realParent, NodeFS.readlinkSync(real)), links + 1)
        : real;
    } catch {
      return real;
    }
  };
  return (path: string) => networks.size > 0 && realPath(NodePath.resolve(path), 0) === null;
};

let lookup = makeNetworkLookup(new Set());
let mountsReadAt = Number.NEGATIVE_INFINITY;

/** Whether `path` is on a network mount. Never waits for that mount. Always false outside Linux. */
export const isOnNetworkMount = (path: string): boolean => {
  const now = performance.now();
  if (now - mountsReadAt >= MOUNTS_TTL_MS) {
    mountsReadAt = now;
    let mountInfo = "";
    try {
      mountInfo = NodeFS.readFileSync("/proc/self/mountinfo", "utf8");
    } catch {
      // Only Linux has the file.
    }
    lookup = makeNetworkLookup(parseNetworkMounts(mountInfo));
  }
  return lookup(path);
};

/**
 * Run by queued work as soon as it depends on a network mount, which can hang for as long as it
 * likes. The queue then stops counting that work, so that work in local folders gets its place.
 */
export const LeaveQueue = Context.Reference<Effect.Effect<void>>("rs3/networkMounts/LeaveQueue", {
  defaultValue: () => Effect.void,
});

// A call on a hung mount holds one of libuv's 4 workers until the mount answers, even when its
// caller has given up. Local files, sockets and WebSocket compression need the other two.
const networkPermits = Semaphore.makeUnsafe(2);

/** Runs one file call on a network mount. Its permit is held until the call itself returns. */
export const limitNetworkCall = <A, E, R>(call: Effect.Effect<A, E, R>) =>
  Effect.uninterruptibleMask((restore) =>
    restore(networkPermits.take(1)).pipe(
      Effect.andThen(call.pipe(Effect.ensuring(networkPermits.release(1)), Effect.forkDetach)),
      Effect.flatMap((fiber) => restore(Fiber.join(fiber))),
    ),
  );

/** `call` with the network limit on the path it takes first. */
export const limitedPromise = <F extends (...args: never) => Promise<unknown>>(call: F): F =>
  new Proxy(call, {
    apply: (target, self, args: Array<unknown>) => {
      const run = () => Reflect.apply(target, self, args) as Promise<unknown>;
      return typeof args[0] === "string" && isOnNetworkMount(args[0])
        ? Effect.runPromise(networkPermits.take(1)).then(() =>
            run().finally(() => Effect.runSync(networkPermits.release(1))),
          )
        : run();
    },
  });

// Looked up per call: a call replaced in the module, as tests do, must take effect.
const limited = <
  Name extends
    | "access"
    | "lstat"
    | "open"
    | "readdir"
    | "readlink"
    | "realpath"
    | "rmdir"
    | "stat"
    | "statfs"
    | "utimes"
    | "writeFile",
>(
  name: Name,
): (typeof NodeFSP)[Name] =>
  new Proxy(NodeFSP[name], {
    apply: (_, self, args) => Reflect.apply(limitedPromise(NodeFSP[name]), self, args),
  });

/** `node:fs/promises` for project folders, with the calls on network mounts limited. */
export const ProjectFSP = {
  constants: NodeFSP.constants,
  access: limited("access"),
  lstat: limited("lstat"),
  open: limited("open"),
  readdir: limited("readdir"),
  readlink: limited("readlink"),
  realpath: limited("realpath"),
  rmdir: limited("rmdir"),
  stat: limited("stat"),
  statfs: limited("statfs"),
  utimes: limited("utimes"),
  writeFile: limited("writeFile"),
};

/**
 * Runs calls under `permits`, except those on a network mount: a mount that hangs would keep the
 * permits from every local folder. `layerFileSystem` limits those by themselves.
 */
export const limitLocalCalls =
  (permits: Semaphore.Semaphore) =>
  (path: string) =>
  <A, E, R>(call: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
    Effect.suspend(() => (isOnNetworkMount(path) ? call : permits.withPermits(1)(call)));

/** Limits the calls on network mounts, so one that hangs leaves workers for everything else. */
export const layerFileSystem = Layer.effect(
  FileSystem.FileSystem,
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const limit =
      <Args extends ReadonlyArray<unknown>, A, E, R>(
        call: (path: string, ...args: Args) => Effect.Effect<A, E, R>,
      ) =>
      (path: string, ...args: Args) =>
        Effect.suspend(() =>
          isOnNetworkMount(path) ? limitNetworkCall(call(path, ...args)) : call(path, ...args),
        );
    const limitBoth =
      <Args extends ReadonlyArray<unknown>, A, E, R>(
        call: (from: string, to: string, ...args: Args) => Effect.Effect<A, E, R>,
      ) =>
      (from: string, to: string, ...args: Args) =>
        Effect.suspend(() =>
          isOnNetworkMount(from) || isOnNetworkMount(to)
            ? limitNetworkCall(call(from, to, ...args))
            : call(from, to, ...args),
        );
    const limitTemp =
      <Options extends { readonly directory?: string | undefined }, A, E, R>(
        call: (options?: Options) => Effect.Effect<A, E, R>,
      ) =>
      (options?: Options) =>
        options?.directory === undefined
          ? call(options)
          : limit(() => call(options))(options.directory);
    return FileSystem.make({
      ...fs,
      access: limit(fs.access),
      chmod: limit(fs.chmod),
      chown: limit(fs.chown),
      copyFile: limitBoth(fs.copyFile),
      link: limitBoth(fs.link),
      lstat: limit(fs.lstat),
      makeDirectory: limit(fs.makeDirectory),
      makeTempDirectory: limitTemp(fs.makeTempDirectory),
      makeTempDirectoryScoped: limitTemp(fs.makeTempDirectoryScoped),
      makeTempFile: limitTemp(fs.makeTempFile),
      makeTempFileScoped: limitTemp(fs.makeTempFileScoped),
      open: limit(fs.open),
      readDirectory: limit(fs.readDirectory),
      readDirectoryEntries: limit(fs.readDirectoryEntries),
      readFile: limit(fs.readFile),
      readLink: limit(fs.readLink),
      realPath: limit(fs.realPath),
      // A whole tree takes minutes, in which one permit would hold up every other call. Same for `copy`.
      remove: (path, options) =>
        options?.recursive ? fs.remove(path, options) : limit(fs.remove)(path, options),
      rename: limitBoth(fs.rename),
      stat: limit(fs.stat),
      symlink: limitBoth(fs.symlink),
      truncate: limit(fs.truncate),
      utimes: limit(fs.utimes),
      writeFile: limit(fs.writeFile),
    });
  }),
);
