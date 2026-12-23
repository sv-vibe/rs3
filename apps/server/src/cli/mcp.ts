import { EnvironmentHttpApi } from "@t3tools/contracts";
import { isLocalLoopbackHost } from "@t3tools/shared/hostClassification";
import * as Console from "effect/Console";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as References from "effect/References";
import * as Schema from "effect/Schema";
import { Command, Flag, GlobalFlag } from "effect/cli";
import * as CliError from "effect/cli/CliError";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpApiClient from "effect/http-api/HttpApiClient";

import { readLiveServerRuntimeState } from "../serverRuntimeState.ts";
import { projectLocationFlags, resolveCliAuthConfig } from "./config.ts";

const encodeUrl = Schema.encodeEffect(
  Schema.fromJsonString(Schema.Struct({ url: Schema.String, connect: Schema.Boolean })),
);

const mcpUrlCommand = Command.make("url", {
  ...projectLocationFlags,
  json: Flag.Boolean("json").pipe(Flag.withDescription("Print the URL as JSON.")),
}).pipe(
  Command.withDescription("Print the MCP URL of the running server on this machine."),
  Command.withHandler(
    Effect.fn("cli.mcp.url")(function* (flags) {
      const config = yield* resolveCliAuthConfig(flags, yield* GlobalFlag.LogLevel, {
        quietLogs: true,
        prepareDirectories: false,
      });
      const running = yield* readLiveServerRuntimeState(config.serverRuntimeStatePath).pipe(
        Effect.provideService(References.MinimumLogLevel, "None"),
      );
      if (Option.isNone(running)) {
        return yield* new CliError.UserError({
          cause: "server-not-running",
          userMessage: `No running T3 Code server uses ${config.baseDir}. Start T3 Code, then retry.`,
        });
      }
      const { origin } = running.value;
      const client = yield* HttpApiClient.group(EnvironmentHttpApi, {
        group: "metadata",
        httpClient: yield* HttpClient.HttpClient,
        baseUrl: origin,
      });
      yield* client.descriptor().pipe(
        Effect.timeout("5 seconds"),
        Effect.scoped,
        Effect.mapError(
          (cause) =>
            new CliError.UserError({
              cause,
              userMessage: "Could not reach the running T3 Code server.",
            }),
        ),
      );
      const endpoint = new URL("/mcp", origin);
      if (endpoint.protocol !== "https:" && !isLocalLoopbackHost(endpoint.hostname)) {
        return yield* new CliError.UserError({
          cause: "no-mcp-url",
          userMessage: "MCP sign-in requires HTTPS or localhost.",
        });
      }
      const url = endpoint.href;
      yield* Console.log(flags.json ? yield* encodeUrl({ url, connect: false }) : url);
    }),
  ),
);

export const mcpCommand = Command.make("mcp").pipe(
  Command.withDescription("Connect outside agents to this environment over MCP."),
  Command.withSubcommands([mcpUrlCommand]),
);
