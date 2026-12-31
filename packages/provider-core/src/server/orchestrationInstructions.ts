const THEME_ROUTING = `- A user who asks by name to restyle rs3 itself means the app they run: \`rs3_theme_read\`, then \`rs3_theme_set\`. One who says they are working on rs3's source, or on a project's own styles, wants a file edit.
`;

// Only a server in a node group serves these tools, so only its agents carry the line.
const NODE_ROUTING = `- Work on another of the user's machines, or a GPU there: \`rs3_environment_links\` lists them with their load. Helper there: \`delegate_task\` with \`target.environmentId\`. Moving this thread there: \`rs3_thread_handoff\`, which asks the user. rs3 reserves no GPU: check the load again right before you use one.
`;

export interface Rs3OrchestrationOptions {
  readonly themeRouting?: boolean;
  readonly nodeGroup?: boolean;
}

const rs3OrchestrationSections = (
  nativeSubagents = true,
  { themeRouting = false, nodeGroup = false }: Rs3OrchestrationOptions = {},
): ReadonlyArray<string> => [
  `## rs3 orchestration

Ordinary coding tasks need no rs3 tools.

- ${
    nativeSubagents
      ? `Subagents: use your native tool when the child uses your provider, a model it offers and no settings beyond yours. Use \`delegate_task\` for another provider's model (native types too), user-asked settings, children past native slots, a separate checkout (\`isolation:"worktree"\`), or \`delegate_task\` by name. For background agents use \`delegate_task\`.`
      : `Use \`delegate_task\` for subagents, including when the child uses your provider and model. Set \`isolation:"worktree"\` for a separate checkout.`
  } Workflow only when asked.
- Call \`orchestrator_capabilities\` once per thread, before the first \`delegate_task\`. Again only after an error or a user-named provider change. Settings go in \`target.options\`. Provider or model unavailable: say so. Never switch unasked or fall back to native tools, Workflow or CLIs. Never make a child's checkout in the shell or in \`task\`.
- Start a new \`delegate_task\` by default for reviews and re-checks. Include the original brief, prior findings and objections.
- User wants to keep working with a reviewer: \`rs3_thread_send\` to the delegate's thread even after it ends. Native: the provider's follow-up tool, if any.
- Give reviewers in separate worktrees a reachable commit or patch. Remote review of unpushed work: paste the complete local \`git diff --binary\` against their base into the task or follow-up, with relevant new files and uncommitted edits.
- Fix small findings yourself. Asked for fewer delegates or none: \`task_cancel\` the extras, no replacements.
- Follow a running delegate's \`next\`. Don't poll it (\`task_status\`, \`sleep\`, watchers, Monitor, ScheduleWakeup). Stop a delegate run you replace or no longer need with \`task_cancel\`, never \`rs3_thread_interrupt\` on a \`childThreadId\`.
- As a subagent or child, do the work yourself. Start no subagents unless your task says to.`,
  `- \`rs3_thread_launch\` and \`create_threads\` make new top-level threads, only when the user asks for a new thread. "Subagent", "delegate", and "parallel" never mean one. Worktree thread: set \`workspaceStrategy\`. Honor a requested base. Otherwise independent work uses the default branch as \`remote/branch\` with \`startFromOrigin:true\`; with no remote, use the local default. Required unpublished commits and dependent work use their local base. Shell worktrees don't bind it, and no checkout setup in its prompt. No \`workspaceStrategy\`: project root, not your worktree.
- Given a thread id, \`rs3_thread_read\` it before you answer about it. To look back past a compaction, \`rs3_thread_read\` this thread (id: \`rs3_thread_list\`), never a transcript file, even if the summary names it. Asked to settle a thread, this one too: \`rs3_thread_organize\`.
- In your reply, mention a thread by its \`link\`, verbatim, never a plain title or bare id.
- A login, token, PIN, pairing code or sudo password only the user can give: call \`request_secret\`, not a chat ask or a handoff. Not for access you have. If \`sudo -n\` needs a password, reuse this thread's valid sudo file (<24h, same user@host), else \`delivery: "file"\`. \`sudo -S -p '' <cmd> < "$file"\` (other input: file arg). Asked only to schedule: \`schedule_task\` without running its prompt.
- Adding or changing an MCP server for rs3's agents: \`rs3_mcp_server_update\`, never settings.json.
${nodeGroup ? NODE_ROUTING : ""}${themeRouting ? THEME_ROUTING : ""}- ${
    // Leading with the tool makes a harness that reads its description peek at rs3's theme before a project edit.
    themeRouting
      ? `Asked by name to change what rs3's own sidebar thread rows show: \`rs3_theme_set\` does that too`
      : `\`rs3_theme_set\` also arranges rs3's own sidebar thread rows. Asked by name to change what they show: use it`
  }, never settings.json, and rs3's source only when asked to edit it. Any other sidebar is the project's: edit its files.
- rs3 tools may load late. Try the name once before calling it absent.`,
  `### Visuals

- Answer data with a trend or comparison with a chart and show any visual asked for here: pass an HTML file or inline HTML to \`html_preview\`, then \`html_render\`. A screenshot file or text reply doesn't show it. Never start a server for it. Local images: absolute paths, unresized. Page tools write only on user request. Never use them to show results. An image to post, send or use elsewhere: a \`.png\` file path, never \`html_render\`.`,
];

const rs3OrchestrationInstructions = (options: Rs3OrchestrationOptions = {}) => `

${rs3OrchestrationSections(true, options).join("\n\n")}
`;

export const RS3_CODE_ORCHESTRATION_INSTRUCTIONS = rs3OrchestrationInstructions();
const NODE_GROUP_ORCHESTRATION_INSTRUCTIONS = rs3OrchestrationInstructions({ nodeGroup: true });

const RS3_PROMPT_START = /^<rs3_code(?:_orchestration)?_instructions>/;
const RS3_PROMPT_INSTRUCTIONS_ENVELOPE =
  /^<rs3_code(?:_orchestration)?_instructions>[\s\S]*?<\/rs3_code(?:_orchestration)?_instructions>\s*<user_request>(?:\r?\n([\s\S]*)\r?\n|([\s\S]*))<\/user_request>(?=\s*$|\s*<runtime_info>)/;
const RS3_RUNTIME_START = "<runtime_info>In case you're asked: you are running in rs3";

/** Skips an optional `open...close` section; indexOf keeps the scan linear. */
const skipSection = (text: string, open: string, close: string): string | null => {
  if (!text.startsWith(open)) return text;
  const end = text.indexOf(close, open.length);
  return end === -1 ? null : text.slice(end + close.length).trimStart();
};

/** Whether `text` is exactly a buildRuntimeInstructions block; a quoted one with more text after is not. */
function isRs3RuntimeBlock(text: string): boolean {
  const infoEnd = text.indexOf("</runtime_info>");
  if (infoEnd === -1 || /[\r\n]/.test(text.slice(0, infoEnd))) return false;
  const rest = skipSection(
    text.slice(infoEnd + "</runtime_info>".length).trimStart(),
    "<pull_request_linking>",
    "</pull_request_linking>",
  );
  if (rest === null) return false;
  return (
    skipSection(
      rest
        .replace(/^(?:Use `rs3_feedback`|`rs3_feedback` reports are wanted)[^\n]*\n?/, "")
        .trimStart(),
      "<workspace_folders>",
      "</workspace_folders>",
    ) === ""
  );
}

/** Where the user's text ends before a trailing runtime block, or -1 when the text ends otherwise. */
function rs3RuntimeSuffixStart(text: string): number {
  const start = text.lastIndexOf(RS3_RUNTIME_START);
  if (start === -1 || !isRs3RuntimeBlock(text.slice(start))) return -1;
  return text.slice(0, start).replace(/(?:^\s+|\r?\n)$/, "").length;
}

/** Unwraps rs3's prompt envelope and drops its runtime block when a provider echoes or replays a user prompt. */
export function stripRs3PromptInstructions(text: string): string {
  if (RS3_PROMPT_START.test(text)) {
    const match = RS3_PROMPT_INSTRUCTIONS_ENVELOPE.exec(text);
    return match?.[1] ?? match?.[2] ?? text;
  }
  // ACP can append changed runtime instructions to a plain follow-up without a separator.
  const end = rs3RuntimeSuffixStart(text);
  return end === -1 ? text : text.slice(0, end);
}

function prependRs3OrchestrationInstructions(prompt: string, instructions: string): string {
  return `<rs3_code_orchestration_instructions>${instructions.trim()}</rs3_code_orchestration_instructions>\n\n<user_request>\n${prompt}\n</user_request>`;
}

/** For providers whose instructions ride on the prompt, so a compacted conversation loses them. */
export function rs3OrchestrationPrompt(input: {
  readonly prompt: string;
  readonly hasRs3Mcp: boolean;
  readonly orchestrationDelivered: boolean;
  /** Guidance for this provider's own tools, sent until `providerInstructionsDelivered`. */
  readonly providerInstructions?: string;
  readonly providerInstructionsDelivered?: boolean;
}): string {
  if (!input.hasRs3Mcp) return input.prompt;
  const instructions = [
    input.orchestrationDelivered ? undefined : RS3_CODE_ORCHESTRATION_INSTRUCTIONS,
    input.providerInstructionsDelivered === true ? undefined : input.providerInstructions,
  ].flatMap((part) => (part === undefined ? [] : [part.trim()]));
  return instructions.length === 0
    ? input.prompt
    : prependRs3OrchestrationInstructions(input.prompt, instructions.join("\n\n"));
}

export function rs3OrchestrationSystemPrompt(
  hasRs3Mcp: boolean,
  nodeGroup = false,
): string | undefined {
  if (!hasRs3Mcp) return undefined;
  return nodeGroup ? NODE_GROUP_ORCHESTRATION_INSTRUCTIONS : RS3_CODE_ORCHESTRATION_INSTRUCTIONS;
}
