import {
  EnvironmentHttpApi,
  type EnvironmentId,
  type NodeGroupAuthorizedNode,
  type NodeGroupId,
  type NodeGroupKey,
  type NodeGroupMember,
  type NodeGroupNodeCheck,
  type ParsedPeerSshAddress,
  parsePeerSshAddress,
  PeerLinkError,
  PeerSshAddress,
  SshPublicKey,
} from "@rs3/contracts";
import * as HostProcess from "@rs3/shared/HostProcess";
import * as KeyedLock from "@rs3/shared/KeyedLock";
import * as NetService from "@rs3/shared/Net";
import type * as SshAuth from "@rs3/ssh/auth";
import * as SshCommand from "@rs3/ssh/command";
import { SshCommandError, SshPairingError } from "@rs3/ssh/errors";
import * as SshTunnel from "@rs3/ssh/tunnel";
import * as Context from "effect/Context";
import * as Digest from "effect/crypto/Digest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpApi from "effect/http-api/HttpApi";
import * as HttpApiClient from "effect/http-api/HttpApiClient";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import * as Redacted from "effect/Redacted";
import * as References from "effect/References";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";

import packageJson from "../../package.json" with { type: "json" };
import * as ServerConfig from "../config.ts";
import * as ProcessRunner from "../processRunner.ts";
import {
  authorizeCommand,
  authorizedLine,
  isPlainEnvironmentId,
  withdrawCommand,
  withGroupMembers,
  withLine,
  withoutLine,
} from "./authorizedKeys.ts";

/** A node this one trusts already: its host keys are in this node's own known hosts. */
export interface PeerSshNode {
  readonly environmentId: EnvironmentId;
  readonly address: PeerSshAddress;
}

/** The local end of a tunnel, and the port of the server at its other end. */
export interface PeerTunnel {
  readonly baseUrl: string;
  readonly remotePort: number;
}

export interface PeerSshEnrolled extends NodeGroupAuthorizedNode {
  /** False when this node's key was let in there before. */
  readonly added: boolean;
}

/** What `inspect` finds. The command to paste is the caller's, who knows the key to let in. */
export type PeerSshInspection = Omit<NodeGroupNodeCheck, "command">;

/**
 * Everything rs3 does with ssh between nodes: this node's own key, the few lines it owns in
 * `~/.ssh/authorized_keys`, its own known hosts, and the tunnels to other nodes. It knows nothing
 * of links or groups. Passwords, keys and pairing codes never reach a log, an error or argv.
 */
export class PeerSsh extends Context.Service<
  PeerSsh,
  {
    /** This node's public key. The key pair is made on first use. */
    readonly publicKey: Effect.Effect<SshPublicKey, PeerLinkError>;
    /** The keys this machine's SSH server answers with, read from the server itself. */
    readonly hostKeys: Effect.Effect<ReadonlyArray<SshPublicKey>, PeerLinkError>;
    /** The user this server runs as, whose `authorized_keys` it writes. */
    readonly username: string;
    /** The host key at an address and how the server's user can sign in. Changes nothing there. */
    readonly inspect: (address: PeerSshAddress) => Effect.Effect<PeerSshInspection, PeerLinkError>;
    /** The line for `authorized_keys` that lets `key` in, and a command that adds it there. */
    readonly authorizedLine: (key: NodeGroupKey) => {
      readonly line: string;
      readonly command: string;
    };
    /**
     * First contact: adds this node's line there, as the server's user (or with the password, used
     * once), then signs in with this node's own key, starts rs3 there if it does not run and asks
     * it who it is. Only `hostKey` is accepted.
     */
    readonly enrol: (input: {
      readonly address: PeerSshAddress;
      readonly hostKey: SshPublicKey;
      readonly password?: Redacted.Redacted | undefined;
      readonly key: NodeGroupKey;
    }) => Effect.Effect<PeerSshEnrolled, PeerLinkError>;
    /** Takes this node's line out there again, signed in with the key it lets in. */
    readonly withdraw: (node: PeerSshNode, key: NodeGroupKey) => Effect.Effect<void, PeerLinkError>;
    /** Trusts these host keys, and no others, as the node's from now on. */
    readonly trust: (
      environmentId: EnvironmentId,
      hostKeys: ReadonlyArray<SshPublicKey>,
    ) => Effect.Effect<void, PeerLinkError>;
    /**
     * This machine's address as a node sees it: `host` if that name leads back here from there,
     * otherwise the address the connection comes from. Undefined when neither can be told, as with a
     * node behind a jump host.
     */
    readonly ownHostSeenFrom: (
      node: PeerSshNode,
      host: string,
    ) => Effect.Effect<string | undefined, PeerLinkError>;
    /** The host, user and port an address stands for in the server user's own ssh config. */
    readonly resolveAddress: (address: PeerSshAddress) => Effect.Effect<ParsedPeerSshAddress>;
    /** Adds one line to `authorized_keys` here, beside what the group already has. */
    readonly authorize: (key: NodeGroupKey) => Effect.Effect<void, PeerLinkError>;
    /** Takes that line out again. */
    readonly deauthorize: (key: NodeGroupKey) => Effect.Effect<void, PeerLinkError>;
    /**
     * Makes the group's lines in `authorized_keys` here, and this node's known hosts, match
     * `members` exactly. No members removes them all. Every other line stays as it is.
     */
    readonly syncMembers: (
      groupId: NodeGroupId,
      members: ReadonlyArray<NodeGroupMember>,
      /** Nodes that are no members now but are still to be told, so their host keys stay known. */
      departing?: ReadonlyArray<EnvironmentId>,
    ) => Effect.Effect<void, PeerLinkError>;
    /**
     * The open tunnel to rs3 on a node, as the base URL of its local end. Callers share one tunnel;
     * a call opens it when there is none, starting rs3 there if needed, and fails with the reason.
     * It does not check who answers: `PeerLinks` does, before any credential goes through.
     */
    readonly tunnel: (node: PeerSshNode) => Effect.Effect<PeerTunnel, PeerLinkError>;
    /** Completes when the node's tunnel ends, or at once when none is open. */
    readonly awaitClosed: (environmentId: EnvironmentId) => Effect.Effect<void>;
    readonly close: (environmentId: EnvironmentId) => Effect.Effect<void>;
    /**
     * A one-time pairing code from rs3 on the node, made there over SSH, to sign the link of
     * `forEnvironmentId` in with, and the key rs3 there proves itself with (`nodeLinkProof`).
     */
    readonly pairingCode: (
      node: PeerSshNode,
      forEnvironmentId: EnvironmentId,
    ) => Effect.Effect<
      { readonly code: Redacted.Redacted; readonly proofKey: Redacted.Redacted },
      PeerLinkError
    >;
  }
>()("rs3/peer/PeerSsh") {}

const MetadataApi = HttpApi.make(EnvironmentHttpApi.identifier)
  .add(EnvironmentHttpApi.groups.metadata)
  .annotateMerge(EnvironmentHttpApi.annotations);

/** Who answers at the local end of a tunnel. Sends nothing secret. */
export const describePeer = Effect.fn("PeerSsh.describePeer")(function* (
  httpClient: HttpClient.HttpClient,
  baseUrl: string,
) {
  const client = yield* HttpApiClient.makeWith(MetadataApi, { httpClient, baseUrl });
  return yield* client.metadata.descriptor().pipe(
    Effect.timeout("10 seconds"),
    // No cause: a decode error can carry the response body.
    Effect.mapError((error) =>
      Schema.isSchemaError(error)
        ? new PeerLinkError({
            reason: "incompatible",
            message: "rs3 there answers in a way this version does not understand. Update both.",
          })
        : new PeerLinkError({ reason: "unreachable", message: "rs3 there does not answer." }),
    ),
  );
});

type RemoteFailure =
  | SshCommandError
  | SshPairingError
  | { readonly _tag: string; readonly message: string };

const HOST_KEY_REFUSED =
  /host key verification failed|remote host identification has changed|no .* host key is known/iu;
const SIGN_IN_REFUSED = /permission denied \(|too many authentication failures/iu;

/** The last line ssh or the script there printed, which is where both say what went wrong. */
const lastLine = (output: string) =>
  (SshCommand.getLastNonEmptyOutputLine(output) ?? "").replace(/^ssh: /u, "").slice(0, 300);

/** What rs3 there said when it did not start: a server's error is followed by its stack. */
const rs3Failure = (output: string) => {
  const line = output.split("\n").find((text) => /\b(?:FATAL|ERROR)\b|\bError: /u.test(text));
  return line === undefined
    ? lastLine(output)
    : line.replace(/^.*?\b(?:FATAL|ERROR)\b(?: \([^)]*\))?: /u, "").slice(0, 300);
};

/** Ends a message that quotes another program, for clients that put more text behind it. */
const withDetail = (message: string, detail: string) =>
  `${detail === "" ? message : `${message}: ${detail.replace(/\.$/u, "")}`}.`;

/** Why ssh to `address` failed, in words a user can act on. Never holds what a command printed as its result. */
const failureAt =
  (address: PeerSshAddress) =>
  (error: RemoteFailure): PeerLinkError => {
    // Of a proxy or jump host that failed, this last line says less than the one before it.
    const stderr = ("stderr" in error ? error.stderr : "").replace(
      /^Connection closed by UNKNOWN port \d+\s*$/imu,
      "",
    );
    if (HOST_KEY_REFUSED.test(stderr)) {
      return new PeerLinkError({
        reason: "ssh_host_key",
        message: `${address} answers with another SSH host key than the one this node trusts. If the machine was set up again, remove it from the group and add it again.`,
      });
    }
    if (SIGN_IN_REFUSED.test(stderr)) {
      return new PeerLinkError({
        reason: "ssh_auth",
        message: `${address} does not let this node's key in.`,
      });
    }
    if (/administratively prohibited/iu.test(stderr)) {
      return new PeerLinkError({
        reason: "ssh_forwarding",
        message: `The SSH server at ${address} forbids port forwarding, which links need (AllowTcpForwarding in its sshd_config).`,
      });
    }
    if (/connection (?:closed|reset) by .* port \d+/iu.test(stderr)) {
      return new PeerLinkError({
        reason: "ssh_unreachable",
        message: `The SSH server at ${address} closed the connection. Many do that for a while after a few refused sign-ins. Try again in a minute.`,
      });
    }
    if (/policy does not allow/iu.test(stderr)) {
      return new PeerLinkError({ reason: "disabled", message: lastLine(stderr) });
    }
    // ssh itself exits with 255 and is killed on a timeout; anything else is the command there.
    if ("exitCode" in error && (error.exitCode === null || error.exitCode === 255)) {
      return new PeerLinkError({
        reason: "ssh_unreachable",
        message: withDetail(`${address} does not answer over SSH`, lastLine(stderr)),
      });
    }
    return new PeerLinkError({
      reason: "rs3_unavailable",
      message: withDetail(`rs3 at ${address} did not start or answer`, rs3Failure(stderr)),
    });
  };

const localFailure = (message: string) => (cause: unknown) =>
  Effect.logWarning(message, { cause }).pipe(
    Effect.andThen(Effect.fail(new PeerLinkError({ reason: "storage", message }))),
  );

const hostAlias = (environmentId: EnvironmentId) => `rs3-${environmentId}`;
/** Stands for a machine that is asked who it is, before its environment ID is known. */
const NEW_HOST_ALIAS = "rs3-new-node";

// Read as a list of patterns in which `%` starts a token.
const optionPath = (path: string) => `"${path.replaceAll("%", "%%")}"`;

const options = (...values: ReadonlyArray<string>) => values.flatMap((value) => ["-o", value]);

/** Trusts one file and one name in it, and hands nothing of this machine on. */
const trusting = (alias: string, knownHosts: string) => [
  ...options(
    `HostKeyAlias=${alias}`,
    `UserKnownHostsFile=${optionPath(knownHosts)}`,
    "GlobalKnownHostsFile=/dev/null",
    "StrictHostKeyChecking=yes",
    "UpdateHostKeys=no",
    "CheckHostIP=no",
  ),
  // Another connection of the user's would bring its own sign-in and host key check.
  ...options("ControlMaster=no", "ControlPath=none", "ForwardAgent=no", "ForwardX11=no"),
];

const targetOf = (address: PeerSshAddress) => {
  const { username, host, port } = parsePeerSshAddress(address)!;
  return { alias: host, hostname: host, username, port };
};

/** What `ssh -G` printed: each setting of the user's ssh config for one machine. */
const readSettings = (config: string) =>
  new Map(
    config.split("\n").map((line) => {
      const [name = "", ...value] = line.trim().split(" ");
      return [name, value.join(" ")] as const;
    }),
  );
type SshSettings = ReturnType<typeof readSettings>;

/** The command that connects through another machine, when the config names one. */
const proxyOf = (settings: SshSettings) => {
  const jumps = settings.get("proxyjump")?.split(",") ?? [];
  const last = jumps.pop();
  if (last === undefined || last === "none") {
    const command = settings.get("proxycommand");
    return command === "none" ? undefined : command;
  }
  // Not `-J`: with it, ssh reads no config for the machines on the way either, where the user signs in.
  return [
    "ssh -o BatchMode=yes",
    ...(jumps.length === 0 ? [] : [`-J '${jumps.join(",")}'`]),
    `-W '[%h]:%p' '${last.includes("://") ? last : `ssh://${last}`}'`,
  ].join(" ");
};

/**
 * The way to a machine from the user's ssh config, for a connection that reads none: who to sign in
 * as, where, and through what. Its keys, agents and forwards are left out on purpose.
 */
const wayIn = (settings: SshSettings) => {
  const same = ["User", "HostName", "Port", "AddressFamily", "BindAddress", "BindInterface"];
  const proxy = proxyOf(settings);
  return [
    "-F",
    "none",
    ...options(
      ...same.flatMap((name) => {
        const value = settings.get(name.toLowerCase());
        return value === undefined ? [] : [`${name}=${value}`];
      }),
      ...(proxy === undefined
        ? []
        : [`ProxyCommand=${proxy}`, `ProxyUseFdpass=${settings.get("proxyusefdpass") ?? "no"}`]),
    ),
  ];
};

export const formatAddress = ({ username, host, port }: ParsedPeerSshAddress): string =>
  `${username === null ? "" : `${username}@`}${host.includes(":") ? `[${host}]` : host}${port === null ? "" : `:${port}`}`;

const isAddress = Schema.is(PeerSshAddress);
/** `address` with the user to sign in as there. A directory service can have names it cannot hold. */
export const addressAs = (
  address: PeerSshAddress,
  username: string,
): Effect.Effect<PeerSshAddress, PeerLinkError> => {
  const composed = formatAddress({ ...parsePeerSshAddress(address)!, username });
  return isAddress(composed)
    ? Effect.succeed(composed)
    : Effect.fail(
        new PeerLinkError({
          reason: "incompatible",
          message: `The user there is called ${username}, which has characters that a node's address cannot hold. Run rs3 there as another user.`,
        }),
      );
};

const isSshPublicKey = Schema.is(SshPublicKey);
/** The keys in lines of `[host] type key [comment]`. */
const publicKeysIn = (text: string, field: 0 | 1) =>
  text
    .split("\n")
    .filter((line) => !line.startsWith("#"))
    .map((line) =>
      line
        .trim()
        .split(/\s+/u)
        .slice(field, field + 2)
        .join(" "),
    )
    .filter((key): key is SshPublicKey => isSshPublicKey(key));

interface OpenTunnel extends PeerTunnel {
  readonly address: PeerSshAddress;
  readonly isOpen: Effect.Effect<boolean>;
  readonly scope: Scope.Closeable;
  readonly closed: Deferred.Deferred<void>;
}

const make = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const digest = yield* Digest.Digest;
  const processes = yield* ProcessRunner.ProcessRunner;
  const httpClient = yield* HttpClient.HttpClient;
  const { stateDir } = yield* ServerConfig.ServerConfig;
  const home = yield* HostProcess.HomeDirectory;
  const username = (yield* HostProcess.Username) ?? "";
  const context = yield* Effect.context<
    | FileSystem.FileSystem
    | Path.Path
    | Digest.Digest
    | HttpClient.HttpClient
    | NetService.NetService
    | ChildProcessSpawner.ChildProcessSpawner
  >();
  const layerScope = yield* Scope.Scope;
  // The context of this layer also holds its scope, which would keep every tunnel open until the server stops.
  const services = Context.omit(Scope.Scope)(context);

  const directory = path.join(stateDir, "node-ssh");
  const identity = path.join(directory, "id_ed25519");
  const knownHosts = path.join(directory, "known_hosts");
  const authorizedKeys = path.join(home, ".ssh", "authorized_keys");
  const files = yield* Semaphore.make(1);

  // `@rs3/ssh` warns of every failure with its output. Here they are expected, retried for hours
  // while a node is away, and `PeerLinks` logs each change once.
  const ssh = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
    effect.pipe(
      Effect.provideService(References.MinimumLogLevel, "Error"),
      Effect.provide(services),
    );

  const ensureIdentity = Effect.gen(function* () {
    yield* fs.makeDirectory(directory, { recursive: true, mode: 0o700 });
    yield* fs.chmod(directory, 0o700);
    if (!(yield* fs.exists(identity))) {
      yield* Effect.scoped(
        Effect.gen(function* () {
          const making = path.join(yield* fs.makeTempDirectoryScoped({ directory }), "key");
          yield* processes.run({
            command: "ssh-keygen",
            args: ["-q", "-t", "ed25519", "-N", "", "-C", "rs3", "-f", making],
          });
          yield* fs.rename(making, identity);
        }),
      );
    }
    // From the key itself, so there is no second file to lose or to disagree with it.
    const { stdout } = yield* processes.run({
      command: "ssh-keygen",
      args: ["-y", "-f", identity],
    });
    return yield* Effect.fromNullishOr(publicKeysIn(stdout, 0)[0]);
  }).pipe(
    files.withPermits(1),
    Effect.catch(
      localFailure("This node could not make its SSH key. It needs OpenSSH's ssh and ssh-keygen."),
    ),
  );
  let ownKey: SshPublicKey | undefined;
  const publicKey = Effect.suspend(() =>
    ownKey === undefined
      ? Effect.tap(ensureIdentity, (key) => Effect.sync(() => void (ownKey = key)))
      : Effect.succeed(ownKey),
  );

  const hostKeys = Effect.gen(function* () {
    // The server itself says which keys it uses, if it listens on the usual port; its files say so
    // where it does not.
    const scanned = yield* processes
      .run({ command: "ssh-keyscan", args: ["-T", "3", "127.0.0.1"], timeout: "10 seconds" })
      .pipe(
        Effect.map(({ stdout }) => publicKeysIn(stdout, 1)),
        Effect.orElseSucceed(() => []),
      );
    const names = yield* fs.readDirectory("/etc/ssh").pipe(Effect.orElseSucceed(() => []));
    const read = yield* Effect.forEach(
      names.filter((name) => /^ssh_host_.*_key\.pub$/u.test(name)),
      (name) =>
        fs.readFileString(path.join("/etc/ssh", name)).pipe(
          Effect.map((text) => publicKeysIn(text, 0)),
          Effect.orElseSucceed(() => []),
        ),
    );
    const keys = [...new Set([...scanned, ...read.flat()])].toSorted().slice(0, 16);
    if (keys.length === 0) {
      return yield* new PeerLinkError({
        reason: "ssh_unreachable",
        message:
          "No SSH server runs on this machine. The other nodes reach it over SSH, so it needs one.",
      });
    }
    return keys;
  });

  const sshConfig = (address: PeerSshAddress) =>
    ssh(
      SshCommand.runSshCommand(targetOf(address), { batchMode: "yes", preHostArgs: ["-G"] }),
    ).pipe(
      Effect.map(({ stdout }) => stdout),
      Effect.orElseSucceed(() => ""),
    );
  /**
   * This node's own key and nothing else, against the keys that file `known` has for `alias`. ssh
   * adds the key files its config names to those of the command line, and could then sign in with
   * one of the user's keys after the group's was taken away. So it reads no config here.
   */
  const keyAuth = (address: PeerSshAddress, alias: string, known: string) =>
    sshConfig(address).pipe(
      Effect.map((config): SshAuth.SshAuthOptions => ({
        batchMode: "yes",
        sshArgs: [
          ...wayIn(readSettings(config)),
          "-i",
          identity.replaceAll("%", "%%"),
          ...options("IdentitiesOnly=yes", "PreferredAuthentications=publickey"),
          ...trusting(alias, known),
        ],
      })),
    );
  const linkAuth = ({ environmentId, address }: PeerSshNode) =>
    keyAuth(address, hostAlias(environmentId), knownHosts);
  /**
   * This node's key, then whatever the user's own ssh would offer, in one connection. OpenSSH
   * counts refused sign-ins, and turns the whole machine away for a while after a few of them.
   */
  const anyAuth = Effect.fnUntraced(function* (address: PeerSshAddress, pinned: string) {
    // Naming one key file turns the default ones off, so they are named as well.
    const users = (yield* sshConfig(address))
      .split("\n")
      .filter((line) => line.startsWith("identityfile "))
      .map((line) => `IdentityFile=${line.slice("identityfile ".length)}`);
    return {
      batchMode: "yes",
      sshArgs: [
        "-i",
        identity.replaceAll("%", "%%"),
        ...options("PreferredAuthentications=publickey,gssapi-with-mic,hostbased", ...users),
        ...trusting(NEW_HOST_ALIAS, pinned),
      ],
    } satisfies SshAuth.SshAuthOptions;
  });
  const passwordAuth = (pinned: string, password: Redacted.Redacted): SshAuth.SshAuthOptions => ({
    authSecret: Redacted.value(password),
    batchMode: "no",
    interactiveAuth: true,
    sshArgs: [
      ...options(
        "PreferredAuthentications=keyboard-interactive,password",
        "PubkeyAuthentication=no",
        "NumberOfPasswordPrompts=1",
      ),
      ...trusting(NEW_HOST_ALIAS, pinned),
    ],
  });

  const run = (address: PeerSshAddress, auth: SshAuth.SshAuthOptions, command: string) =>
    ssh(
      SshCommand.runSshCommand(targetOf(address), {
        ...auth,
        remoteCommandArgs: [command],
        timeoutMs: 30_000,
      }),
    );
  const signsIn = (address: PeerSshAddress, auth: SshAuth.SshAuthOptions) =>
    run(address, auth, "true").pipe(
      Effect.as(true),
      Effect.catchIf(
        (error) => error._tag === "SshCommandError" && SIGN_IN_REFUSED.test(error.stderr),
        () => Effect.succeed(false),
      ),
    );

  /** Known hosts with one key for `NEW_HOST_ALIAS`, or none yet. */
  const pinnedFile = (hostKey?: SshPublicKey) =>
    fs.makeTempFileScoped({ prefix: "rs3-host-key-" }).pipe(
      Effect.tap((file) =>
        hostKey === undefined
          ? Effect.void
          : fs.writeFileString(file, `${NEW_HOST_ALIAS} ${hostKey}\n`),
      ),
      Effect.catch(localFailure("This node could not write a temporary file.")),
    );

  const fingerprintOf = (hostKey: SshPublicKey) =>
    digest.digest(Digest.sha256, Buffer.from(hostKey.split(" ")[1]!, "base64")).pipe(
      Effect.orDie,
      Effect.map((hash) => `SHA256:${Buffer.from(hash).toString("base64").replace(/=+$/u, "")}`),
    );

  const inspect: PeerSsh["Service"]["inspect"] = Effect.fn("PeerSsh.inspect")(function* (address) {
    yield* publicKey;
    const found = yield* pinnedFile();
    const target = targetOf(address);
    // Signs in with nothing: ssh writes the host key down first, and the refusal names the ways in.
    const refusal = yield* ssh(
      SshCommand.runSshCommand(target, {
        remoteCommandArgs: ["true"],
        timeoutMs: 20_000,
        batchMode: "yes",
        sshArgs: [
          ...options(
            "PreferredAuthentications=none",
            "HashKnownHosts=no",
            "StrictHostKeyChecking=no",
          ),
          ...trusting(NEW_HOST_ALIAS, found),
        ],
      }),
    ).pipe(Effect.result);
    const hostKey = publicKeysIn(
      yield* fs.readFileString(found).pipe(Effect.orElseSucceed(() => "")),
      1,
    )[0];
    const output =
      refusal._tag === "Failure" && refusal.failure._tag === "SshCommandError"
        ? refusal.failure.stderr
        : "";
    if (hostKey === undefined) {
      return yield* refusal._tag === "Failure"
        ? failureAt(address)(refusal.failure)
        : new PeerLinkError({
            reason: "ssh_unreachable",
            message: `${address} did not show its SSH host key.`,
          });
    }
    const fingerprint = yield* fingerprintOf(hostKey);
    const pinned = yield* pinnedFile(hostKey);
    const [trusted, signsInNow] = yield* Effect.all(
      [
        // With the user's own known hosts. `-v` names the key that passed, which has to be this one.
        ssh(
          SshCommand.runSshCommand(target, {
            remoteCommandArgs: ["true"],
            timeoutMs: 20_000,
            batchMode: "yes",
            sshArgs: [
              "-v",
              ...options(
                "PreferredAuthentications=none",
                "StrictHostKeyChecking=yes",
                "ControlPath=none",
                "ForwardAgent=no",
              ),
            ],
          }),
        ).pipe(
          Effect.map(({ stderr }) => stderr),
          Effect.catch((error) =>
            Effect.succeed(error._tag === "SshCommandError" ? error.stderr : ""),
          ),
          Effect.map(
            (log) =>
              !HOST_KEY_REFUSED.test(log) &&
              log.includes(`Server host key:`) &&
              log.includes(fingerprint),
          ),
        ),
        anyAuth(address, pinned).pipe(
          Effect.flatMap((auth) => signsIn(address, auth)),
          Effect.orElseSucceed(() => false),
        ),
      ],
      { concurrency: "unbounded" },
    );
    return {
      address,
      hostKey: { key: hostKey, fingerprint, trusted },
      signIn: signsInNow
        ? "ready"
        : /\([^)]*(?:password|keyboard-interactive)[^)]*\)/u.test(output)
          ? "password"
          : "command",
    } satisfies PeerSshInspection;
  }, Effect.scoped);

  const readText = (file: string) =>
    fs.readFile(file).pipe(
      Effect.map((bytes) => Buffer.from(bytes).toString("latin1")),
      Effect.catchIf(
        (error) => error.reason._tag === "NotFound",
        () => Effect.succeed(""),
      ),
    );

  /** Changes `authorized_keys` through its own inode, so mode, owner and a symlink stay. */
  const editAuthorizedKeys = Effect.fn("PeerSsh.editAuthorizedKeys")(
    function* (edit: (contents: string) => string) {
      const contents = yield* readText(authorizedKeys);
      const next = edit(contents);
      if (next === contents) return;
      if (contents === "") {
        yield* fs.makeDirectory(path.dirname(authorizedKeys), { recursive: true, mode: 0o700 });
      }
      if (next.startsWith(contents)) {
        const file = yield* fs.open(authorizedKeys, { flag: "a", mode: 0o600 });
        yield* file.writeAll(Buffer.from(next.slice(contents.length), "latin1"));
        return yield* file.sync;
      }
      // Lines only move towards the start, so whatever a crash leaves still has all of the user's.
      const file = yield* fs.open(authorizedKeys, { flag: "r+" });
      const bytes = Buffer.from(next, "latin1");
      yield* file.writeAll(bytes);
      yield* file.truncate(bytes.length);
      yield* file.sync;
    },
    Effect.scoped,
    // Between writing and shortening the file holds lines twice, so nothing may stop it there.
    Effect.uninterruptible,
    files.withPermits(1),
    Effect.catch(localFailure(`This node could not change ${authorizedKeys}.`)),
  );

  const requirePlainIds = (ids: ReadonlyArray<EnvironmentId>) =>
    ids.every(isPlainEnvironmentId)
      ? Effect.void
      : Effect.fail(
          new PeerLinkError({
            reason: "incompatible",
            message: "A node's environment ID holds characters that rs3 does not accept.",
          }),
        );

  /** Rewrites this node's own known hosts: `lines`, and those it has for the names to keep. */
  const editKnownHosts = Effect.fn("PeerSsh.editKnownHosts")(
    function* (keep: (alias: string) => boolean, lines: ReadonlyArray<string>) {
      const kept = (yield* readText(knownHosts))
        .split("\n")
        .filter((line) => line !== "" && keep(line.split(" ")[0]!));
      const next = [...kept, ...lines].map((line) => `${line}\n`).join("");
      yield* fs.makeDirectory(directory, { recursive: true, mode: 0o700 });
      yield* fs.writeFileString(`${knownHosts}.next`, next);
      yield* fs.rename(`${knownHosts}.next`, knownHosts);
    },
    files.withPermits(1),
    Effect.catch(localFailure("This node could not save the host keys of the other nodes.")),
  );
  const knownHostLines = (environmentId: EnvironmentId, keys: ReadonlyArray<SshPublicKey>) =>
    keys.map((key) => `${hostAlias(environmentId)} ${key}`);

  const trust: PeerSsh["Service"]["trust"] = Effect.fn("PeerSsh.trust")(
    function* (environmentId, keys) {
      yield* requirePlainIds([environmentId]);
      yield* editKnownHosts(
        (alias) => alias !== hostAlias(environmentId),
        knownHostLines(environmentId, keys),
      );
    },
  );

  const syncMembers: PeerSsh["Service"]["syncMembers"] = Effect.fn("PeerSsh.syncMembers")(
    function* (groupId, members, departing = []) {
      yield* requirePlainIds(members.map((member) => member.environmentId));
      yield* editAuthorizedKeys((contents) =>
        withGroupMembers(
          contents,
          groupId,
          members.map(({ environmentId, ssh }) => ({ environmentId, publicKey: ssh.publicKey })),
        ),
      );
      const stay = new Set(departing.map(hostAlias));
      yield* editKnownHosts(
        (alias) => stay.has(alias),
        members.flatMap(({ environmentId, ssh }) => knownHostLines(environmentId, ssh.hostKeys)),
      );
    },
  );

  const authorize: PeerSsh["Service"]["authorize"] = Effect.fn("PeerSsh.authorize")(
    function* (key) {
      yield* requirePlainIds([key.environmentId]);
      yield* editAuthorizedKeys((contents) => withLine(contents, authorizedLine(key)));
    },
  );

  const deauthorize: PeerSsh["Service"]["deauthorize"] = Effect.fn("PeerSsh.deauthorize")(
    function* (key) {
      yield* editAuthorizedKeys((contents) => withoutLine(contents, authorizedLine(key)));
    },
  );

  const runner = { archiveVersion: packageJson.version, anyInstalledVersion: true };
  // Marks a server that a link started, so an app that connects over SSH does not stop it.
  const launcherId = yield* digest
    .digest(Digest.sha256, new TextEncoder().encode(`rs3-node-link:${stateDir}`))
    .pipe(
      Effect.orDie,
      Effect.map((hash) => Buffer.from(hash).toString("hex").slice(0, 32)),
    );

  /** A tunnel to rs3 there, which is started when it does not run. */
  const connect = Effect.fn("PeerSsh.connect")(function* (
    address: PeerSshAddress,
    authOptions: SshAuth.SshAuthOptions,
  ) {
    const target = targetOf(address);
    const { remotePort, remoteHost } = yield* SshTunnel.launchOrReuseRemoteServer(
      target,
      authOptions,
      runner,
      launcherId,
    );
    const tunnel = yield* SshTunnel.openSshTunnel({ target, remotePort, remoteHost, authOptions });
    return { ...tunnel, remotePort };
  }, ssh);

  const enrol: PeerSsh["Service"]["enrol"] = Effect.fn("PeerSsh.enrol")(function* (input) {
    const { address, hostKey, password } = input;
    yield* publicKey;
    const pinned = yield* pinnedFile(hostKey);
    const own = yield* keyAuth(address, NEW_HOST_ALIAS, pinned);
    const fail = failureAt(address);
    const line = authorizedLine(input.key);
    const auth =
      password === undefined ? yield* anyAuth(address, pinned) : passwordAuth(pinned, password);
    const letIn = run(
      address,
      auth,
      `grep -aqsxF "${line}" ~/.ssh/authorized_keys || echo missing; ${authorizeCommand(line)}`,
    ).pipe(
      Effect.map(({ stdout }) => stdout.includes("missing")),
      Effect.mapError((error) => {
        const failure = fail(error);
        return failure.reason !== "ssh_auth"
          ? failure
          : new PeerLinkError({
              reason: "ssh_auth",
              message:
                password === undefined
                  ? `${address} does not let this node in without a password.`
                  : `${address} did not accept the password.`,
            });
      }),
    );
    const takeBack = run(address, own, withdrawCommand(line)).pipe(
      Effect.catch(() => run(address, auth, withdrawCommand(line))),
      Effect.catch((error) =>
        Effect.logWarning("This node's key could not be taken out of a machine again", {
          address,
          line,
          message: fail(error).message,
        }),
      ),
    );
    const enrolled = Effect.gen(function* () {
      if (!(yield* signsIn(address, own).pipe(Effect.mapError(fail)))) {
        return yield* new PeerLinkError({
          reason: "ssh_auth",
          message: `The SSH server at ${address} does not take this node's key from ~/.ssh/authorized_keys. Look at its log, and at AuthorizedKeysFile and PubkeyAuthentication in its sshd_config.`,
        });
      }
      const user = yield* run(address, own, "id -un").pipe(
        Effect.map(({ stdout }) => lastLine(stdout)),
        Effect.mapError(fail),
      );
      yield* addressAs(address, user);
      const { baseUrl } = yield* connect(address, own).pipe(Effect.mapError(fail));
      const descriptor = yield* describePeer(httpClient, baseUrl);
      yield* trust(descriptor.environmentId, [hostKey]);
      return {
        environmentId: descriptor.environmentId,
        label: descriptor.label,
        username: user,
        hostKeys: [hostKey],
      };
    });
    return yield* Effect.uninterruptibleMask((restore) =>
      Effect.gen(function* () {
        const added = yield* restore(letIn);
        const node = yield* restore(enrolled).pipe(
          Effect.onError(() => (added ? takeBack : Effect.void)),
        );
        return { ...node, added };
      }),
    );
  }, Effect.scoped);

  const withdraw: PeerSsh["Service"]["withdraw"] = Effect.fn("PeerSsh.withdraw")(
    function* (node, key) {
      yield* run(node.address, yield* linkAuth(node), withdrawCommand(authorizedLine(key))).pipe(
        Effect.mapError(failureAt(node.address)),
      );
    },
  );

  const ownHostSeenFrom: PeerSsh["Service"]["ownHostSeenFrom"] = Effect.fn(
    "PeerSsh.ownHostSeenFrom",
  )(function* (node, host) {
    // Through another machine, that one's address is what the node sees.
    if (proxyOf(readSettings(yield* sshConfig(node.address))) !== undefined) return undefined;
    const { stdout } = yield* run(
      node.address,
      yield* linkAuth(node),
      `sh -c 'echo "from \${SSH_CONNECTION%% *}"; getent ahosts "${host}" | while read -r a rest; do echo "name $a"; done'`,
    ).pipe(Effect.mapError(failureAt(node.address)));
    const lines = stdout.split("\n").map((line) => line.trim());
    const from = lines.find((line) => line.startsWith("from "))?.slice("from ".length);
    // An IPv6 address with a scope is good on that one machine only.
    if (from === undefined || from === "" || from.includes("%")) return undefined;
    if (lines.includes(`name ${from}`)) return host;
    return from.includes(":") ? `[${from}]` : from;
  });

  const resolveAddress: PeerSsh["Service"]["resolveAddress"] = Effect.fn("PeerSsh.resolveAddress")(
    function* (address) {
      const typed = parsePeerSshAddress(address)!;
      const resolved = yield* SshCommand.resolveSshTarget(typed.host).pipe(
        ssh,
        Effect.orElseSucceed(() => undefined),
      );
      const port = typed.port ?? resolved?.port ?? null;
      return {
        username: typed.username ?? resolved?.username ?? null,
        host: resolved?.hostname ?? typed.host,
        port: port === 22 ? null : port,
      };
    },
  );

  const tunnels = new Map<EnvironmentId, OpenTunnel>();
  const opening = yield* KeyedLock.make<EnvironmentId>();
  const closeTunnel = (environmentId: EnvironmentId, tunnel: OpenTunnel) =>
    Effect.suspend(() => {
      if (tunnels.get(environmentId) === tunnel) tunnels.delete(environmentId);
      Deferred.doneUnsafe(tunnel.closed, Exit.void);
      return Scope.close(tunnel.scope, Exit.void);
    });

  const tunnel: PeerSsh["Service"]["tunnel"] = Effect.fn("PeerSsh.tunnel")(function* (node) {
    const { environmentId, address } = node;
    yield* requirePlainIds([environmentId]);
    return yield* opening.withLock(
      environmentId,
      Effect.gen(function* () {
        const current = tunnels.get(environmentId);
        if (current !== undefined) {
          if (current.address === address && (yield* current.isOpen)) return current;
          yield* closeTunnel(environmentId, current);
        }
        yield* publicKey;
        return yield* Effect.uninterruptibleMask((restore) =>
          Effect.gen(function* () {
            const scope = yield* Scope.fork(layerScope);
            const { baseUrl, remotePort, isOpen, exited } = yield* restore(
              Effect.flatMap(linkAuth(node), (auth) => connect(address, auth)),
            ).pipe(
              Scope.provide(scope),
              Effect.onError(() => Scope.close(scope, Exit.void)),
              Effect.mapError(failureAt(address)),
            );
            const opened: OpenTunnel = {
              address,
              baseUrl,
              remotePort,
              isOpen,
              scope,
              closed: Deferred.makeUnsafe<void>(),
            };
            tunnels.set(environmentId, opened);
            yield* exited.pipe(
              Effect.andThen(closeTunnel(environmentId, opened)),
              Effect.forkIn(layerScope),
            );
            return opened;
          }),
        );
      }),
    );
  });

  const awaitClosed: PeerSsh["Service"]["awaitClosed"] = Effect.fn("PeerSsh.awaitClosed")(
    function* (environmentId) {
      const open = tunnels.get(environmentId);
      if (open !== undefined) yield* Deferred.await(open.closed);
    },
  );
  const close: PeerSsh["Service"]["close"] = Effect.fn("PeerSsh.close")(function* (environmentId) {
    const open = tunnels.get(environmentId);
    if (open !== undefined) yield* closeTunnel(environmentId, open);
  });

  const pairingCode: PeerSsh["Service"]["pairingCode"] = Effect.fn("PeerSsh.pairingCode")(
    function* (node, forEnvironmentId) {
      const { address } = node;
      yield* requirePlainIds([forEnvironmentId]);
      const issued = yield* SshTunnel.issueRemotePairingToken(
        targetOf(address),
        yield* linkAuth(node),
        runner,
        ["--node", forEnvironmentId],
      ).pipe(ssh, Effect.mapError(failureAt(address)));
      if (issued.proofKey === undefined) {
        return yield* new PeerLinkError({
          reason: "incompatible",
          message: `rs3 at ${address} is a version without node groups. Update it.`,
        });
      }
      return { code: Redacted.make(issued.credential), proofKey: Redacted.make(issued.proofKey) };
    },
  );

  return PeerSsh.of({
    publicKey,
    hostKeys,
    username,
    inspect,
    authorizedLine: (key) => {
      const line = authorizedLine(key);
      return { line, command: authorizeCommand(line) };
    },
    enrol,
    withdraw,
    trust,
    ownHostSeenFrom,
    resolveAddress,
    authorize,
    deauthorize,
    syncMembers,
    tunnel,
    awaitClosed,
    close,
    pairingCode,
  });
});

export const layer = Layer.effect(PeerSsh, make).pipe(Layer.provide(ProcessRunner.layer));
