// oxlint-disable effecttsgo/node-builtin-import -- OpenCode consumes a streaming HTTP endpoint.
import * as NodeHttp from "node:http";

import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";

const encodeConfig = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));
const models = {
  showcase: "Showcase",
  "multi-turn": "Multi turn",
  approval: "Write approval",
  question: "Question",
  "todo-list": "Plan and reads",
  "command-output": "Command output",
  "bench-heavy": "Heavy turn",
  "bench-stream": "Long stream",
};

interface Chat {
  model: string;
  messages: { role: string; content?: string | { text?: string }[] | null }[];
  tools?: unknown[];
}

function reply(chat: Chat, res: NodeHttp.ServerResponse) {
  const { model, messages } = chat;
  const last = messages.at(-1);
  const prompt =
    typeof last?.content === "string"
      ? last.content
      : (last?.content?.map((part) => part.text ?? "").join("\n") ?? "");
  const chunk = (delta: unknown, finish_reason: string | null = null) =>
    res.write(
      `data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model, choices: [{ index: 0, delta, finish_reason }] })}\n\n`,
    );
  const done = () => res.end("data: [DONE]\n\n");
  const say = (content: string) => chunk({ role: "assistant", content });
  const finish = (content: string) => {
    say(content);
    chunk({}, "stop");
    done();
  };
  res.writeHead(200, { "content-type": "text/event-stream" });
  if (!chat.tools?.length || /Return( only)?( a)? JSON|JSON (object )?with keys/i.test(prompt)) {
    finish(
      JSON.stringify({
        title:
          prompt.match(/User message(?: after the fork)?:\n([^\n]+)/)?.[1]?.slice(0, 80) ??
          prompt.match(/Conversation before the fork[^\n]*\nUSER:\n([^\n]+)/)?.[1]?.slice(0, 80) ??
          "Scenario work",
        needsRefinement: false,
        subject: "Add offline proof",
        body: "Adds proof.txt",
        branch: "offline-proof",
      }),
    );
    return;
  }
  const tool = (name: string, args: unknown) => {
    chunk({
      role: "assistant",
      tool_calls: [
        {
          index: 0,
          id: `call_${messages.length}`,
          type: "function",
          function: { name, arguments: JSON.stringify(args) },
        },
      ],
    });
    chunk({}, "tool_calls");
    done();
  };
  if (model === "bench-heavy")
    return finish(
      Array.from(
        { length: 40 },
        (_, i) => `### Module ${i}

Checked the exported function and its callers.

\`\`\`ts
export const value = ${i};
\`\`\``,
      ).join("\n\n"),
    );
  if (model === "bench-stream") {
    const stream = Effect.runFork(
      Effect.gen(function* () {
        for (let n = 1; n < 3600; n++) {
          yield* Effect.sleep("250 millis");
          say(`Checking module ${n}…\n\n`);
        }
        finish("Done.");
      }),
    );
    res.once("close", () => stream.interruptUnsafe());
    return;
  }
  if (last?.role === "user") {
    if (model === "question" && prompt.includes("Compare the globs.")) {
      chunk({
        role: "assistant",
        reasoning_content:
          "Compare **/*.ts, **/foo/**, and dist/**, then verify **bold**/path, `<Button>`, `Promise<void>` and (a+b)**2 = 4.",
      });
    }
    if (model === "approval")
      return tool("bash", { command: "echo probe > probe.txt", description: "Write probe file" });
    if (model === "question")
      return tool("question", {
        questions: [
          {
            header: "Scope",
            question: prompt.includes("Compare the globs.")
              ? "Which glob should I use?"
              : "Which scope?",
            options: [
              { label: "Local", description: "Local changes" },
              { label: "Global", description: "All changes" },
            ],
          },
        ],
      });
    if (model === "command-output")
      return tool("bash", {
        command: `node -e 'console.log(JSON.stringify({requestId:"keep-me"}))'`,
        description: "node -e (print JSON)",
      });
    if (model === "todo-list")
      return tool("todowrite", {
        todos: ["Inspect package.json", "Inspect tsconfig.json", "Report completion"].map(
          (content) => ({ content, status: "completed", priority: "high" }),
        ),
      });
    if (model === "showcase") return tool("read", { filePath: "README.md" });
  }
  if (model === "showcase") {
    say("The project has a single math module.\n\n");
    const timer = Effect.runFork(
      Effect.sleep("5 seconds").pipe(Effect.map(() => finish("This turn is a replay."))),
    );
    res.once("close", () => timer.interruptUnsafe());
    return;
  }
  if (model === "todo-list") return finish("todo list fixture complete");
  if (model === "command-output") return finish("The command printed one JSON line.");
  if (model === "approval") return finish("Created the requested probe file.");
  if (model === "question") return finish("plan questions fixture complete");
  finish(
    messages.filter((m) => m.role === "user").length > 1
      ? "second fixture turn complete"
      : "first fixture turn complete",
  );
}

export const startModel = Effect.fn("scenario.startModel")(function* (home: string) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const server = NodeHttp.createServer((req, res) => {
    if (req.url === "/v1/models") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ data: Object.keys(models).map((id) => ({ id })) }));
      return;
    }
    if (req.url !== "/v1/chat/completions") {
      res.writeHead(404).end();
      return;
    }
    let body = "";
    req
      .setEncoding("utf8")
      .on("data", (data) => {
        body += data;
      })
      .on("end", () => {
        try {
          reply(JSON.parse(body) as Chat, res);
        } catch {
          if (!res.headersSent) res.writeHead(400);
          res.end();
        }
      });
  });
  yield* Effect.acquireRelease(
    Effect.promise(
      () =>
        new Promise<void>((resolve, reject) =>
          server.once("error", reject).listen(0, "127.0.0.1", resolve),
        ),
    ),
    () =>
      Effect.sync(() => {
        server.close();
        server.closeAllConnections();
      }),
  );
  const addr = server.address();
  if (!addr || typeof addr === "string") return yield* Effect.die("Missing model port");
  const config = path.join(home, ".config", "opencode");
  yield* fs.makeDirectory(config, { recursive: true });
  yield* fs.writeFileString(
    path.join(config, "opencode.json"),
    yield* encodeConfig({
      model: "local/showcase",
      small_model: "local/showcase",
      enabled_providers: ["local"],
      autoupdate: false,
      share: "disabled",
      provider: {
        local: {
          npm: "@ai-sdk/openai-compatible",
          name: "Local",
          options: { baseURL: `http://127.0.0.1:${addr.port}/v1`, apiKey: "local" },
          models: Object.fromEntries(
            Object.entries(models).map(([id, name]) => [
              id,
              {
                name,
                reasoning: id === "question",
                attachment: true,
                modalities: { input: ["text", "image"], output: ["text"] },
                tool_call: true,
                limit: { context: 64000, output: 4000 },
              },
            ]),
          ),
        },
      },
    }),
  );
  return {
    HOME: home,
    XDG_CONFIG_HOME: path.join(home, ".config"),
    XDG_DATA_HOME: path.join(home, ".local/share"),
    XDG_STATE_HOME: path.join(home, ".local/state"),
    XDG_CACHE_HOME: path.join(home, ".cache"),
    OPENCODE_DISABLE_FREE_MODELS: "1",
    OPENCODE_DISABLE_MODELS_FETCH: "true",
    OPENCODE_CONFIG: path.join(config, "opencode.json"),
  };
});
