import {
  type ProviderSessionTransfer,
  ProviderSessionTransferError,
} from "@rs3/provider-core/server/ProviderAdapter";
import { compareSemverVersions } from "@rs3/shared/semver";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";

import type { OpenCodeRuntimeError } from "../OpenCodeRuntime.ts";
import type { OpenCode2Connection, OpenCode2Server } from "./OpenCode2Server.ts";

/** The first line. One line per session follows, in this order, as OpenCode exported it. */
const Header = Schema.fromJsonString(
  Schema.Struct({
    format: Schema.Literal("rs3-opencode-session/1"),
    openCodeVersion: Schema.String,
    /** Parents first, as the import wants them. */
    sessionIds: Schema.NonEmptyArray(Schema.String),
  }),
);
const encodeHeader = Schema.encodeEffect(Header);
const decodeHeader = Schema.decodeUnknownOption(Header);
const decodeChildren = Schema.decodeUnknownEffect(
  Schema.fromJsonString(
    Schema.Struct({
      data: Schema.Array(Schema.Struct({ id: Schema.String })),
      cursor: Schema.Struct({ next: Schema.optional(Schema.NullOr(Schema.String)) }),
    }),
  ),
);
const decodeFailure = Schema.decodeUnknownOption(
  Schema.fromJsonString(Schema.Struct({ message: Schema.String })),
);

const EXPORT_PREFIX = '{"data":{';
const REQUEST_TIMEOUT = "5 minutes";

const minorOf = (version: string) => version.split(".").slice(0, 2).join(".");

const transferError = (message: string, cause?: unknown) =>
  new ProviderSessionTransferError(cause === undefined ? { message } : { message, cause });

const request = Effect.fnUntraced(function* (
  connection: Pick<OpenCode2Connection, "raw" | "version">,
  what: string,
  ...input: Parameters<OpenCode2Connection["raw"]>
) {
  const answer = yield* connection.raw(...input).pipe(
    Effect.timeout(REQUEST_TIMEOUT),
    Effect.mapError((cause) =>
      transferError(`OpenCode ${connection.version} stopped answering while ${what}.`, cause),
    ),
  );
  if (answer.status >= 200 && answer.status < 300) return answer.text;
  const said = Option.match(decodeFailure(answer.text), {
    onNone: () => `HTTP ${answer.status}`,
    onSome: ({ message }) => message.slice(0, 300),
  });
  return yield* transferError(`OpenCode ${connection.version} failed while ${what}: ${said}`);
});

const sessionPath = (sessionId: string) => `session/${encodeURIComponent(sessionId)}`;

/** The session and those of its subagents, at any depth, parents first. */
const familyOf = Effect.fnUntraced(function* (connection: OpenCode2Connection, rootId: string) {
  const ids: [string, ...string[]] = [rootId];
  for (const id of ids) {
    let query = `parentID=${encodeURIComponent(id)}`;
    for (;;) {
      const text = yield* request(
        connection,
        "listing its sessions",
        "GET",
        `/api/session?${query}`,
      );
      const page = yield* decodeChildren(text).pipe(
        Effect.mapError((cause) => transferError("OpenCode's list of sessions is unknown.", cause)),
      );
      for (const child of page.data) if (!ids.includes(child.id)) ids.push(child.id);
      if (page.data.length === 0 || page.cursor.next == null) break;
      query = `parentID=${encodeURIComponent(id)}&cursor=${encodeURIComponent(page.cursor.next)}`;
    }
  }
  return ids;
});

/** One session as a line of JSON: `{"info":…,"messages":…}`, untouched. */
const readSession = Effect.fnUntraced(function* (connection: OpenCode2Connection, id: string) {
  const text = yield* request(
    connection,
    "exporting the session",
    "GET",
    `/api/experimental/${sessionPath(id)}/export`,
  );
  if (!text.startsWith(EXPORT_PREFIX) || !text.endsWith("}}") || text.includes("\n")) {
    return yield* transferError(`OpenCode ${connection.version} exports sessions in another form.`);
  }
  return text.slice(EXPORT_PREFIX.length - 1, -1);
});

const importLine = (connection: OpenCode2Connection, cwd: string, line: string) =>
  request(
    connection,
    "importing the session",
    "POST",
    "/api/experimental/session/import",
    `{"location":{"directory":${JSON.stringify(cwd)}},${line.slice(1)}`,
  );

const removeIfPresent = Effect.fnUntraced(function* (
  connection: OpenCode2Connection,
  sessionId: string,
) {
  const answer = yield* connection
    .raw("DELETE", `/api/${sessionPath(sessionId)}`)
    .pipe(Effect.mapError((cause) => transferError("OpenCode stopped answering.", cause)));
  if (answer.status !== 404 && (answer.status < 200 || answer.status >= 300)) {
    return yield* transferError(`OpenCode could not remove a session: HTTP ${answer.status}.`);
  }
});

/** Copies sessions as raw JSON through the instance's own OpenCode server. */
export const makeSessionTransfer = (
  server: Pick<OpenCode2Server["Service"], "withConnection">,
  /** Fails for a runtime that is no OpenCode 2. */
  supported: Effect.Effect<void, ProviderSessionTransferError>,
): ProviderSessionTransfer => {
  const connected = <A, E>(
    use: (connection: OpenCode2Connection) => Effect.Effect<A, E>,
  ): Effect.Effect<A, E | ProviderSessionTransferError> =>
    supported.pipe(
      Effect.andThen(
        // The server's own failures and `use`'s share one channel; only the former are renamed.
        server
          .withConnection((connection) => Effect.result(use(connection)))
          .pipe(
            Effect.mapError((cause: OpenCodeRuntimeError) =>
              transferError("OpenCode could not be started.", cause),
            ),
          ),
      ),
      Effect.flatMap(Effect.fromResult),
    );

  return {
    exportSession: (nativeThreadId) =>
      Stream.unwrap(
        connected(
          Effect.fnUntraced(function* (connection) {
            const sessionIds = yield* familyOf(connection, nativeThreadId);
            const header = yield* encodeHeader({
              format: "rs3-opencode-session/1",
              openCodeVersion: connection.version,
              sessionIds,
            }).pipe(Effect.orDie);
            return Stream.make(`${header}\n`).pipe(
              Stream.concat(
                Stream.fromIterable(sessionIds).pipe(
                  // One at a time, each with its own hold on the server: they can be large.
                  Stream.mapEffect((id) => connected((current) => readSession(current, id))),
                  Stream.map((line) => `${line}\n`),
                ),
              ),
            );
          }),
        ),
      ),

    importSession: Effect.fn("OpenCode2SessionTransfer.importSession")(
      ({ nativeThreadId, cwd, session }) =>
        connected(
          Effect.fnUntraced(function* (connection) {
            const [first, ...lines] = yield* session.pipe(
              Stream.splitLines,
              Stream.filter((line) => line !== ""),
              Stream.runCollect,
            );
            const header = Option.getOrUndefined(decodeHeader(first));
            if (
              header === undefined ||
              header.sessionIds[0] !== nativeThreadId ||
              header.sessionIds.length !== lines.length ||
              lines.some((line) => !line.startsWith('{"'))
            ) {
              return yield* transferError("The session's file is damaged or of an unknown form.");
            }
            // An older OpenCode would take the session and drop what it does not know.
            if (
              compareSemverVersions(minorOf(connection.version), minorOf(header.openCodeVersion)) <
              0
            ) {
              return yield* transferError(
                `OpenCode here is older (${connection.version}) than where the session comes from (${header.openCodeVersion}).`,
              );
            }
            const present = yield* connection
              .raw("GET", `/api/${sessionPath(nativeThreadId)}`)
              .pipe(
                Effect.mapError((cause) => transferError("OpenCode stopped answering.", cause)),
              );
            const before =
              present.status === 404
                ? []
                : yield* Effect.flatMap(
                    familyOf(connection, nativeThreadId),
                    Effect.forEach((id) => readSession(connection, id)),
                  );
            // Deleting a session deletes those of its subagents, so an import starts from nothing.
            yield* removeIfPresent(connection, nativeThreadId);
            yield* Effect.forEach(lines, (line) => importLine(connection, cwd, line), {
              discard: true,
            }).pipe(
              Effect.onError(() =>
                removeIfPresent(connection, nativeThreadId).pipe(
                  Effect.andThen(
                    Effect.forEach(before, (line) => importLine(connection, cwd, line), {
                      discard: true,
                    }),
                  ),
                  Effect.ignoreCause({ log: true }),
                ),
              ),
            );
          }),
        ),
    ),

    removeSession: Effect.fn("OpenCode2SessionTransfer.removeSession")((nativeThreadId) =>
      connected((connection) => removeIfPresent(connection, nativeThreadId)),
    ),
  };
};
