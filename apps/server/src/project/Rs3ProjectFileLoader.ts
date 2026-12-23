import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";

import { RS3_PROJECT_FILE_NAME, type Rs3ProjectFile } from "@rs3/contracts";
import { Rs3ProjectFileFromJson } from "@rs3/shared/rs3ProjectFile";

const decodeRs3ProjectFileJson = Schema.decodeEffect(Rs3ProjectFileFromJson);

class Rs3ProjectFileLoadError extends Schema.TaggedError<Rs3ProjectFileLoadError>()(
  "Rs3ProjectFileLoadError",
  {
    operation: Schema.Literals(["read", "decode"]),
    workspaceRoot: Schema.String,
    filePath: Schema.String,
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return `Failed to ${this.operation} ${RS3_PROJECT_FILE_NAME} at ${this.filePath}.`;
  }
}

export class Rs3ProjectFileLoader extends Context.Service<
  Rs3ProjectFileLoader,
  {
    /** Never fails; missing/unreadable/invalid files return none, with warnings for invalid files. */
    readonly load: (workspaceRoot: string) => Effect.Effect<Option.Option<Rs3ProjectFile>>;
  }
>()("rs3/project/Rs3ProjectFileLoader") {}

const logRs3ProjectFileLoadError = (error: Rs3ProjectFileLoadError) =>
  Effect.logWarning(error).pipe(
    Effect.annotateLogs({
      operation: error.operation,
      workspaceRoot: error.workspaceRoot,
      filePath: error.filePath,
      errorTag: error._tag,
    }),
  );

/** @public */
export const make = Effect.gen(function* () {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;

  const load: Rs3ProjectFileLoader["Service"]["load"] = Effect.fn("Rs3ProjectFileLoader.load")(
    function* (workspaceRoot) {
      const filePath = path.join(workspaceRoot, RS3_PROJECT_FILE_NAME);
      const raw = yield* fileSystem.readFileString(filePath).pipe(
        Effect.asSome,
        Effect.catchTags({
          PlatformError: (error) =>
            error.reason._tag === "NotFound"
              ? Effect.succeed(Option.none<string>())
              : logRs3ProjectFileLoadError(
                  new Rs3ProjectFileLoadError({
                    operation: "read",
                    workspaceRoot,
                    filePath,
                    cause: error,
                  }),
                ).pipe(Effect.as(Option.none<string>())),
        }),
      );
      if (Option.isNone(raw)) {
        return Option.none<Rs3ProjectFile>();
      }
      return yield* decodeRs3ProjectFileJson(raw.value).pipe(
        Effect.asSome,
        Effect.catchTags({
          SchemaError: (error) =>
            logRs3ProjectFileLoadError(
              new Rs3ProjectFileLoadError({
                operation: "decode",
                workspaceRoot,
                filePath,
                cause: error,
              }),
            ).pipe(Effect.as(Option.none<Rs3ProjectFile>())),
        }),
      );
    },
  );

  return Rs3ProjectFileLoader.of({ load });
});

export const layer = Layer.effect(Rs3ProjectFileLoader, make);
