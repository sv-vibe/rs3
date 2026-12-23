// A fake GitLab host for the server-metrics soak: the GitLab API the server polls for a
// web client, and a git remote it fetches from, both over HTTPS on loopback. client-metrics also
// gives the branch PR a body, files, commits and comments, so its panel renders real content.
// oxlint-disable effecttsgo/node-builtin-import -- NodeHttpServer takes a node:http2 server; the proxy is raw.
import * as NodeHttp from "node:http";
import * as NodeHttp2 from "node:http2";
import * as NodeNet from "node:net";

import { writeFakeCli } from "@t3tools/provider-testing/fakeCli";
import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer";
import * as HostProcess from "@t3tools/shared/HostProcess";
import type {
  PullRequestListInput,
  PullRequestListResult,
  PullRequestRef,
} from "@t3tools/contracts";
import * as Clock from "effect/Clock";
import * as Console from "effect/Console";
import * as Duration from "effect/Duration";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import { HttpServer, HttpServerRequest, HttpServerResponse } from "effect/http";

import { run, ScenarioError } from "../../scenarios/shell.ts";

const OWNER = "bench";
const REPO = "project";
const HOST = "gitlab.bench.test";

export interface ForgeRequest {
  readonly at: number;
  readonly method: string;
  readonly path: string;
  /** The merge request operation, for list and detail requests. */
  readonly operation: string | undefined;
  readonly status: number;
}

const encodeJson = Schema.encodeSync(Schema.fromJsonString(Schema.Unknown));
/** FNV-1a, enough to tell bodies apart. */
const hash = (text: string) => {
  let value = 0x811c9dc5;
  for (let index = 0; index < text.length; index++) {
    value = Math.imul(value ^ text.charCodeAt(index), 0x01000193) >>> 0;
  }
  return value.toString(16);
};

interface Failure {
  readonly message: string;
}

interface FakePullRequest {
  readonly number: number;
  readonly head: string;
  oid: string;
}

export interface FakePullRequestFile {
  readonly path: string;
  readonly additions: number;
  readonly deletions: number;
  /** A unified diff hunk, as GitLab's REST diff returns it. */
  readonly patch: string;
}

/** What the branch PR shows when its panel opens; without it, those reads answer 404. */
export interface FakePullRequestDetail {
  readonly body: string;
  readonly files: ReadonlyArray<FakePullRequestFile>;
  readonly comments: ReadonlyArray<string>;
  readonly commits: number;
}

/** Serves the fake host until the scope closes. */
export const serveFakeGitLab = Effect.fn("serverMetrics.serveFakeGitLab")(function* (
  options: { readonly detail?: FakePullRequestDetail } = {},
) {
  const detail = options.detail;
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const dir = yield* fs.makeTempDirectoryScoped({ prefix: "t3-server-metrics-forge-" });
  const keyFile = path.join(dir, "key.pem");
  const certFile = path.join(dir, "cert.pem");
  yield* run("openssl", [
    "req",
    "-x509",
    "-newkey",
    "ec",
    "-pkeyopt",
    "ec_paramgen_curve:prime256v1",
    "-nodes",
    "-days",
    "2",
    "-subj",
    `/CN=${HOST}`,
    "-addext",
    `subjectAltName=DNS:${HOST}`,
    "-keyout",
    keyFile,
    "-out",
    certFile,
  ]);
  const bare = path.join(dir, `${REPO}.git`);
  yield* run("git", ["init", "-q", "--bare", bare]);
  const requests: ForgeRequest[] = [];
  const host = HOST;
  const pullRequests: Array<FakePullRequest> = [
    { number: 1, head: "bench/feature", oid: "0".repeat(40) },
    ...[2, 3, 4, 5].map((number) => ({
      number,
      head: `bench/other-${number}`,
      oid: "0".repeat(40),
    })),
  ];

  const actor = { id: 1, username: OWNER, name: "Bench", avatar_url: null };
  const restAnswer = (url: URL, now: number): unknown => {
    const route = decodeURIComponent(url.pathname).replace(/^\/api\/v4\//, "");
    if (route === "user") return actor;
    const project = { id: 1, path_with_namespace: OWNER + "/" + REPO, default_branch: "main" };
    const base = "projects/" + project.path_with_namespace;
    if (route === base) return project;
    const minute = Math.floor(now / 60_000);
    const at = (age: number) => DateTime.formatIso(DateTime.makeUnsafe((minute - age) * 60_000));
    const row = (pr: FakePullRequest) => ({
      id: pr.number,
      iid: pr.number,
      title: "Bench change " + pr.number,
      state: "opened",
      web_url:
        "https://" + host + "/" + project.path_with_namespace + "/-/merge_requests/" + pr.number,
      description: pr.number === 1 ? (detail?.body ?? "Benchmark merge request") : "",
      source_branch: pr.head,
      target_branch: "main",
      sha: pr.oid,
      author: actor,
      source_project_id: 1,
      target_project_id: 1,
      detailed_merge_status: "mergeable",
      created_at: at(600 + pr.number),
      updated_at: at(0),
      head_pipeline: {
        id: pr.number,
        project_id: 1,
        status: pr.number === 1 && minute % 2 === 0 ? "running" : "success",
      },
    });
    if (route === base + "/merge_requests") {
      const branch = url.searchParams.get("source_branch");
      return pullRequests.filter((pr) => !branch || pr.head === branch).map(row);
    }
    const match = /\/merge_requests\/(\d+)(?:\/(.*))?$/.exec(route);
    const pr = pullRequests.find((item) => item.number === Number(match?.[1]));
    if (!match || !pr) return [];
    if (!match[2]) return row(pr);
    if (!detail || pr.number !== 1) return [];
    const size = Number(url.searchParams.get("per_page") ?? 20);
    const start = (Number(url.searchParams.get("page") ?? 1) - 1) * size;
    switch (match[2]) {
      case "notes":
        return detail.comments
          .map((body, id) => ({ id: id + 1, body, author: actor, created_at: at(id) }))
          .slice(start, start + size);
      case "diffs":
        return detail.files
          .map((file) => ({
            old_path: file.path,
            new_path: file.path,
            diff: file.patch,
            new_file: false,
            deleted_file: false,
            renamed_file: false,
          }))
          .slice(start, start + size);
      case "commits":
        return Array.from({ length: detail.commits }, (_, i) => ({
          id: (i + 1).toString(16).padStart(40, "0"),
          title: "Bench commit " + (i + 1),
          author_name: actor.name,
          created_at: at(i),
          committed_date: at(i),
        })).slice(start, start + size);
      default:
        return [];
    }
  };

  const serveGit = Effect.fn("serverMetrics.fakeGitLab.git")(function* (relative: string) {
    if (relative.split("/").includes("..")) return HttpServerResponse.empty({ status: 404 });
    const file = path.join(bare, relative);
    const body = yield* fs.readFile(file).pipe(Effect.option);
    return body._tag === "Some"
      ? HttpServerResponse.uint8Array(body.value, { contentType: "application/octet-stream" })
      : HttpServerResponse.empty({ status: 404 });
  });

  const app = Effect.gen(function* () {
    const request = yield* HttpServerRequest.HttpServerRequest;
    const url = new URL(request.url, "https://127.0.0.1");
    const gitPrefix = `/${OWNER}/${REPO}.git/`;
    let operation: string | undefined;
    let response: HttpServerResponse.HttpServerResponse;
    if (url.pathname.startsWith(gitPrefix)) {
      // Dumb HTTP: a static info/refs makes git fall back to reading the bare repository's files.
      response = yield* serveGit(url.pathname.slice(gitPrefix.length));
    } else {
      const body = restAnswer(url, yield* Clock.currentTimeMillis);
      if (url.pathname.endsWith("/merge_requests")) operation = "list";
      if (/\/merge_requests\/\d+$/.test(url.pathname)) operation = "detail";
      {
        // A weak validator of the body, so an unchanged answer revalidates as a 304.
        const text = encodeJson(body);
        const etag = `W/"${text.length.toString(16)}-${hash(text)}"`;
        response =
          request.headers["if-none-match"] === etag
            ? HttpServerResponse.empty({ status: 304, headers: { etag } })
            : HttpServerResponse.text(text, {
                contentType: "application/json",
                headers: { etag },
              });
      }
    }
    requests.push({
      at: yield* Clock.currentTimeMillis,
      method: request.method,
      path: url.pathname + url.search,
      operation,
      status: response.status,
    });
    return response;
  }).pipe(Effect.orElseSucceed(() => HttpServerResponse.empty({ status: 500 })));

  const key = yield* fs.readFileString(keyFile);
  const cert = yield* fs.readFileString(certFile);
  const context = yield* Layer.build(
    NodeHttpServer.layer(() => NodeHttp2.createSecureServer({ key, cert, allowHTTP1: true }), {
      port: 0,
      host: "127.0.0.1",
    }),
  );
  const port = yield* Effect.gen(function* () {
    yield* HttpServer.serveEffect(Effect.interruptible(app));
    const { address } = yield* HttpServer.HttpServer;
    return address._tag === "UnixPathAddress" ? 0 : address.port;
  }).pipe(Effect.provide(context));
  // Tunnels only the fake host, so nothing the server sends through it reaches the internet.
  const tunnels = new Set<NodeNet.Socket>();
  const proxy = NodeHttp.createServer((_request, response) => {
    response.writeHead(405).end();
  });
  proxy.on("connect", (request: NodeHttp.IncomingMessage, client: NodeNet.Socket) => {
    if (request.url !== `${HOST}:443`) {
      // A refused client may reset before the 403 lands; unhandled, that crashes the harness.
      client.on("error", () => client.destroy());
      client.end("HTTP/1.1 403 Forbidden\r\n\r\n");
      return;
    }
    const upstream = NodeNet.connect(port, "127.0.0.1", () => {
      client.write("HTTP/1.1 200 Connection Established\r\n\r\n");
      upstream.pipe(client);
      client.pipe(upstream);
    });
    for (const socket of [client, upstream]) {
      tunnels.add(socket);
      socket.on("close", () => tunnels.delete(socket));
      socket.on("error", () => {
        client.destroy();
        upstream.destroy();
      });
    }
  });
  const proxyPort = yield* Effect.acquireRelease(
    Effect.callback<number, ScenarioError>((resume) => {
      proxy.once("error", (error) =>
        resume(
          Effect.fail(new ScenarioError({ message: `the fake GitLab proxy: ${error.message}` })),
        ),
      );
      proxy.listen(0, "127.0.0.1", () => {
        const address = proxy.address();
        resume(Effect.succeed(typeof address === "object" && address !== null ? address.port : 0));
      });
    }),
    () =>
      Effect.callback<void>((resume) => {
        for (const socket of tunnels) socket.destroy();
        proxy.closeAllConnections();
        proxy.close(() => resume(Effect.void));
      }),
  );
  writeFakeCli({
    directory: dir,
    name: "glab",
    source: `
      import https from "node:https";
      const args = process.argv.slice(2);
      const host = "${host}";
      if (args[0] === "--version") console.log("glab 1.99.0");
      else if (args[0] === "auth") console.log(host + "\\n  ✓ Logged in to " + host + " as ${OWNER}");
      else {
        const projects = "projects/${OWNER}%2F${REPO}";
        const index = args.indexOf("--source-branch");
        const route = args[0] === "mr"
          ? projects + "/merge_requests" + (args[1] === "view" ? "/" + args.at(-1) : index < 0 ? "" : "?source_branch=" + encodeURIComponent(args[index+1]))
          : (args.find(x => x.startsWith("projects/") || x === "user") ?? "graphql").replace(":fullpath", "${OWNER}%2F${REPO}");
        https.get({ hostname: "127.0.0.1", servername: host, port: ${port}, path: "/api/v4/" + route }, res => res.pipe(process.stdout));
      }
    `,
  });
  const proxyUrl = `http://127.0.0.1:${proxyPort}`;

  /** Publishes the project to the fake remote and checks out a branch with an open PR. */
  const setupProject = Effect.fn("serverMetrics.fakeGitLab.setupProject")(function* (
    project: string,
  ) {
    const git = (args: ReadonlyArray<string>) => run("git", args, { cwd: project });
    yield* git(["switch", "-q", "-c", "bench/feature"]);
    yield* fs.writeFileString(path.join(project, "FEATURE.md"), "# feature\n");
    yield* git(["add", "."]);
    yield* git([
      "-c",
      "user.email=bench@t3.codes",
      "-c",
      "user.name=bench",
      "commit",
      "-qm",
      "feature",
    ]);
    yield* git(["push", "-q", bare, "main", "bench/feature"]);
    yield* run("git", ["--git-dir", bare, "update-server-info"]);
    yield* git(["remote", "add", "origin", `https://${host}/${OWNER}/${REPO}.git`]);
    yield* git(["config", "http.sslCAInfo", certFile]);
    yield* git(["config", "http.proxy", proxyUrl]);
    // A developer's NO_PROXY could send this past the proxy, which is the only route to the host.
    const hostEnvironment = yield* HostProcess.Environment;
    yield* run("git", ["fetch", "-q", "origin"], {
      cwd: project,
      env: {
        ...Object.fromEntries(
          Object.entries(hostEnvironment).filter(
            (entry): entry is [string, string] => entry[1] !== undefined,
          ),
        ),
        NO_PROXY: "",
        no_proxy: "",
        GIT_SSL_CAINFO: certFile,
      },
    });
    yield* git(["branch", "-q", "--set-upstream-to", "origin/bench/feature"]);
    const [feature, main] = (yield* git(["rev-parse", "HEAD", "main"])).stdout.trim().split("\n");
    for (const pr of pullRequests) pr.oid = (pr.number === 1 ? feature : main) ?? pr.oid;
    setupRequests = requests.length;
    publishedMain = main;
  });

  let pushes = 0;
  /** Lands a commit on the remote's main, so the server's next fetch transfers something. */
  const advanceRemote = Effect.gen(function* () {
    const git = (args: ReadonlyArray<string>) => run("git", ["--git-dir", bare, ...args]);
    const commit = (yield* git([
      "-c",
      "user.email=bench@t3.codes",
      "-c",
      "user.name=bench",
      "commit-tree",
      "main^{tree}",
      "-p",
      "main",
      "-m",
      `upstream ${++pushes}`,
    ])).stdout.trim();
    yield* git(["update-ref", "refs/heads/main", commit]);
    yield* git(["update-server-info"]);
  });

  /** Requests the project setup made before the server started, which `verify` leaves out. */
  let setupRequests = 0;
  let publishedMain: string | undefined;
  let fetchedPush = false;
  let completedPolls = 0;
  const failures: Array<string> = [];
  /**
   * What a web client with the pull requests sidebar and the branch's PR open asks for: the list,
   * then the branch PR's summary and checks, every 30 s until interrupted. Failures are kept, not
   * thrown, so one bad answer does not end the soak.
   */
  const pollLikeWebClient = Effect.fn("serverMetrics.fakeGitLab.poll")(function* (rpc: {
    readonly list: (input: PullRequestListInput) => Effect.Effect<PullRequestListResult, Failure>;
    readonly summary: (input: PullRequestRef) => Effect.Effect<unknown, Failure>;
    readonly checks: (input: PullRequestRef) => Effect.Effect<unknown, Failure>;
  }) {
    const record = (what: string) => (error: Failure) =>
      Effect.sync(() => {
        failures.push(`${what}: ${error.message}`);
      });
    while (true) {
      const listed = yield* rpc
        .list({ state: "open" })
        .pipe(Effect.tapError(record("pullRequests.list")), Effect.option);
      const entry =
        listed._tag === "Some"
          ? listed.value.entries.find((row) => row.headBranch === "bench/feature")
          : undefined;
      if (listed._tag === "Some" && entry === undefined) {
        failures.push(`pullRequests.list: no branch PR in ${listed.value.entries.length} rows`);
      }
      if (entry !== undefined) {
        const ref = {
          projectId: entry.projectId,
          host: entry.host,
          repository: entry.repository,
          number: entry.number,
        };
        const completed = yield* Effect.all([rpc.summary(ref), rpc.checks(ref)]).pipe(
          Effect.as(true),
          Effect.catch((error) =>
            record("pullRequests.summary/checks")(error).pipe(Effect.as(false)),
          ),
        );
        if (completed) completedPolls++;
      }
      yield* Effect.sleep(Duration.seconds(30));
    }
  });

  return {
    host,
    bin: dir,
    /** The server's view of the host: the fake CLI and CA, and none of the developer's logins. */
    env: {
      GITLAB_HOST: host,
      GLAB_CONFIG_DIR: dir,
      NODE_EXTRA_CA_CERTS: certFile,
      // Overrides a developer's own GIT_SSL_CAINFO, which would win over the repository's setting.
      GIT_SSL_CAINFO: certFile,
      NODE_USE_ENV_PROXY: "1",
      HTTPS_PROXY: proxyUrl,
      https_proxy: proxyUrl,
      // The fake Anthropic API and the server's own loopback listeners stay direct.
      NO_PROXY: "127.0.0.1,localhost,::1",
      no_proxy: "127.0.0.1,localhost,::1",
    },
    setupProject,
    advanceRemote,
    /** Records whether the project's origin/main moved past setup, i.e. the server fetched a push. */
    checkFetched: (project: string) =>
      run("git", ["rev-parse", "refs/remotes/origin/main"], { cwd: project }).pipe(
        Effect.map(({ stdout }) => {
          fetchedPush = stdout.trim() !== publishedMain;
        }),
      ),
    requests: requests as ReadonlyArray<ForgeRequest>,
    pollLikeWebClient,
    /**
     * Prints what the server asked for, and fails unless it polled pull requests and checks and
     * fetched from the remote. Poller failures are reported, not fatal: a long soak can see one.
     */
    verify: Effect.gen(function* () {
      const counts = new Map<string, number>();
      for (const request of requests.slice(setupRequests)) {
        const key =
          request.operation ??
          (request.path.startsWith(`/${OWNER}/${REPO}.git/`)
            ? request.status !== 200
              ? undefined
              : request.path.startsWith(`/${OWNER}/${REPO}.git/info/refs`)
                ? "git fetch"
                : undefined
            : `${request.method} ${request.path.replace(/\?.*/, "")} ${request.status}`);
        if (key !== undefined) counts.set(key, (counts.get(key) ?? 0) + 1);
      }
      const listed = [...counts].map(([key, count]) => `${key} ×${count}`).join(", ");
      yield* Console.error(`fake GitLab served ${requests.length} requests: ${listed}`);
      if (failures.length > 0) {
        yield* Console.error(
          `fake GitLab: ${failures.length} client polls failed, first: ${failures[0]}`,
        );
      }
      const missing = ["list", "detail", "git fetch"].filter((key) => !counts.has(key));
      if (pushes > 0 && !fetchedPush) missing.push("a fetch that brought in a pushed commit");
      if (completedPolls === 0) missing.push("one full client poll (list, summary, checks)");
      if (missing.length > 0) {
        return yield* new ScenarioError({
          message: `the soak never reached the fake GitLab for ${missing.join(", ")}`,
        });
      }
    }),
  };
});

export type FakeGitLab = Effect.Success<ReturnType<typeof serveFakeGitLab>>;
