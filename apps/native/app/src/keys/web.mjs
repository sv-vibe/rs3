// Writes what the client takes from the product's TypeScript, and what that TypeScript answers to
// generated input, which `cargo test` compares with this port.
// usage: node web.mjs <repo root> [cases per check, default 400] [folder for the cases]
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chance, lines, load, messageMatches, names as threadNames, now, phrase, pick, roll, subject, things, typed as typedQuery } from "../../../core/src/search/made.mjs";

const [repo, count = "400", folder] = process.argv.slice(2);
const here = path.dirname(fileURLToPath(import.meta.url));
const palette = path.join(here, "../palette");
const entry = `
  import "translations";
  export * as web from "./src/keybindings.ts";
  export * as shared from "@rs3/shared/keybindings";
  export * as search from "@rs3/shared/paletteSearch";
  export * as contracts from "@rs3/contracts";
  export * as settings from "./src/components/settings/settingsSearch.ts";
  export * as labels from "./src/components/settings/KeybindingsSettings.logic.ts";
  export * as logic from "./src/components/CommandPalette.logic.ts";
  export * as projects from "@rs3/client-runtime/operations/projects";
  export * as paths from "@rs3/client-runtime/state/projects";
  export * as files from "@rs3/client-runtime/state/filesystem";
  export * as rules from "@rs3/shared/path";
  export { sourceControlClients as hosts } from "@rs3/client-runtime/source-control-clients";
  export { mSource } from "gt-react";
`;
const { web, shared, search, contracts, settings, labels, logic, projects, paths, files, rules, hosts, mSource } = await load(repo, "apps/web", entry);

const write = (file, value) => fs.writeFileSync(file, `${JSON.stringify(value)}\n`);

const { STATIC_KEYBINDING_COMMANDS: commands } = contracts;
lines(path.join(here, "defaults.json"), shared.DEFAULT_KEYBINDINGS);
write(path.join(here, "commands.json"), Object.fromEntries(commands.map((command) => [command, labels.commandLabel(command)])));
const text = (value) => mSource(value);
lines(path.join(palette, "settings.json"), settings.filterAvailableSettingsSearchItems({
  hasEnvironment: true, hasProviderSettingsEnvironment: true, canManageLocalBackend: false, isWslSettingsRowVisible: false, hasThreadAutoSettlement: true, hasTextGeneratorsEnvironment: true, hasMcpGatewayEnvironment: false, hasPrimaryEnvironment: true,
}).filter((item) => !item.desktopOnly && !item.macOnly && !item.windowsOnly).map((item) => ({
  id: item.targetId ?? item.id, title: text(item.title), to: item.to, section: text(settings.SETTINGS_SECTION_LABELS[item.to]),
  words: [...new Set((item.searchTerms ?? []).map(text))], ...(item.keybindingCommand ? { command: item.keybindingCommand } : {}), ...(item.secondary ? { secondary: true } : {}),
})));

write(path.join(palette, "hosts.json"), hosts.definitions.map((host) => ({ kind: host.kind, label: host.pickerLabel, hint: host.repositoryPathHint, publicHost: host.publicHost, clonesOverHttps: host.defaultCloneTransport === "https", isDefault: host.kind === hosts.get(undefined).kind })));

const many = (make, share = 1) => Array.from({ length: Number(count) / share }, make);

const codes = [..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"].map((letter) => `Key${letter}`).concat(Object.keys(shared.EVENT_CODE_SHORTCUT_KEYS), ["Numpad1", "Numpad5", "Enter", "Escape", "Tab", "ArrowUp", "ArrowDown", "Space", "IntlBackslash", "F6", ""]);
const typed = [..."abcdefghijklmnopqrstuvwxyzABKZ0123456789[]{}<>,.;:'\"/?\\|-_=+`~!@#$%^&*() ", ..."üöäßéèçàñ¿å´πΩ√∫˙ışİı", ..."йцукенгшщзфывапролдячсмитьхъ", ..."שדגכעיחלךזסבהנ", ..."αβγδσς", "Dead", "Enter", "Escape", "Esc", "Tab", "ArrowUp", "ArrowDown", "F6", "Unidentified", "Process", "i\u0307"];
/** The press a rule asks for, as a US keyboard sends it. */
const asked = (rule, platform) => {
  const shortcut = shared.parseKeybindingShortcut(rule.key);
  if (shortcut === null) return pressed();
  const { key, modKey, metaKey, ctrlKey, shiftKey, altKey } = shortcut;
  const symbol = Object.keys(shared.EVENT_CODE_SHORTCUT_KEYS).find((code) => shared.EVENT_CODE_SHORTCUT_KEYS[code] === key);
  const above = [...shared.US_SHIFTED_TO_UNSHIFTED_KEYS].find(([, plain]) => plain === key)?.[0];
  return { key: shiftKey ? (above ?? (key.length === 1 ? key.toUpperCase() : key)) : key, code: symbol ?? (/^[a-z]$/.test(key) ? `Key${key.toUpperCase()}` : ""), metaKey: metaKey || (modKey && platform === "MacIntel"), ctrlKey: ctrlKey || (modKey && platform !== "MacIntel"), shiftKey, altKey };
};
const pressed = () => {
  const code = pick(codes);
  const event = { key: pick(typed), code, metaKey: chance(5), ctrlKey: !chance(3), shiftKey: chance(3), altKey: chance(4) };
  // Half of them as a US keyboard sends them.
  if (chance(2)) event.key = code.startsWith("Key") ? (event.shiftKey ? code[3] : code[3].toLowerCase()) : (shared.EVENT_CODE_SHORTCUT_KEYS[code] ?? event.key);
  return chance(6) ? { ...event, altGraph: true } : event;
};
const names = ["terminalFocus", "previewFocus", "editableFocus", "composerFocus", "composerEmpty", "turnRunning", "draftThreadRoute", "modelPickerOpen", "usagePageOpen", "rightPanelOpen"];
const expression = (depth) => {
  if (depth === 0 || chance(3)) return pick([...names, "isMac", "isDesktop", "isWeb", "true", "false", "unknown.name-1"]);
  const [left, right] = [expression(depth - 1), expression(depth - 1)];
  return pick([`!${left}`, `${left} && ${right}`, `${left}||${right}`, `(${left})`, `!(${left} || ${right})`]);
};
const spoilt = (value) => (chance(8) ? value.slice(0, roll(value.length)) + pick(["", "&", "!", "(", ")", "$", " +"]) + value.slice(roll(value.length)) : value);
const shortcut = () => {
  const parts = ["mod", "ctrl", "control", "shift", "alt", "option", "cmd", "meta"].filter(() => chance(4));
  return [...parts, pick(["k", "1", "[", "]", ",", ".", "/", "+", "space", "esc", "enter", "arrowup", "f6", "tab", "л", "ü", "{", "!", "a b", "é"])].join(pick(["+", "+", "+", " + "])).replace(/^./, (first) => (chance(5) ? first.toUpperCase() : first));
};
const rule = () => ({
  key: chance(3) ? pick(shared.DEFAULT_KEYBINDINGS).key : spoilt(shortcut()),
  command: chance(5) ? pick(["script.test.run", "script.build-all.run"]) : pick(commands),
  ...(chance(2) ? {} : { when: spoilt(expression(2)) }),
});
lines(path.join(folder ? `${folder}/keys` : here, "cases.json"), many(() => {
  const custom = Array.from({ length: roll(6) }, rule);
  const active = Array.from({ length: roll(3) }, rule);
  const context = Object.fromEntries(names.filter(() => chance(3)).map((name) => [name, true]));
  const platform = pick(["MacIntel", "Linux x86_64", "Win32"]);
  const event = chance(3) ? pressed() : asked(pick(custom.length > 0 && chance(2) ? custom : shared.DEFAULT_KEYBINDINGS), platform);
  const compiled = shared.mergeWithDefaultKeybindings(shared.compileResolvedKeybindingsConfig(custom));
  const theirs = shared.mergeWithDefaultKeybindings(shared.compileResolvedKeybindingsConfig(active));
  const handled = chance(2) ? ["thread.", "composer.", "chat.", "terminal.", "script.", "model", "right"].filter(() => chance(2)) : null;
  const { altGraph, ...rest } = event;
  const seen = { ...rest, getModifierState: () => altGraph === true };
  const options = { platform, context: { editableFocus: false, ...context }, ...(handled ? { matchCommand: (command) => handled.some((start) => command.startsWith(start)) } : {}) };
  const named = chance(3) ? pick(custom.map((entry) => entry.command).concat(commands.slice(0, 1))) : pick(commands);
  return {
    custom, active, context: Object.keys(context), event, platform, ...(handled ? { handled } : {}), named,
    parsed: custom.map((entry) => shared.compileResolvedKeybindingRule(entry) !== null),
    command: web.resolveShortcutCommand(seen, compiled, options), chat: web.resolveChatShortcutCommand(seen, compiled, theirs, options),
    label: web.shortcutLabelForCommand(compiled, named, { platform, context: options.context }),
    where: web.shortcutLabelForCommand(compiled, named, { platform, context: web.shortcutContextForCommand(compiled, named, { platform }) }),
  };
}));

const item = (value) => ({ kind: "action", value, title: phrase(3), searchTerms: Array.from({ length: roll(4) }, () => phrase(2)), ...(chance(8) ? { secondary: true } : {}), ...(chance(9) ? { disabled: true } : {}), icon: null, run: () => {} });
const list = (name, most) => Array.from({ length: roll(most) }, (_, index) => item(`${name}:${index}`));
lines(path.join(folder ? `${folder}/palette` : palette, "cases.json"), many(() => {
  const threads = Array.from({ length: roll(12) }, (_, index) => {
    const threadSearch = subject(index);
    return { kind: "action", value: `thread:${index}`, title: threadSearch.title, searchTerms: [threadSearch.title], threadSearch, ...(chance(12) ? { secondary: true } : {}), icon: null, run: () => {} };
  });
  const menus = Array.from({ length: roll(3) }, (_, index) => ({ kind: "submenu", value: `menu:${index}`, title: phrase(2) + pick(["", "...", "…"]), searchTerms: [], icon: null, addonIcon: null, groups: [{ value: "choices", label: "Choices", items: list(`choice:${index}`, 5) }] }));
  const actions = [...list("action", 8), ...menus];
  const root = [{ value: "actions", label: "Actions", items: actions }, { value: "recent-threads", label: "Recent Threads", items: threads.slice(0, 2) }];
  const inMenu = menus.length > 0 && chance(4);
  const known = [...things, ...actions.map((entry) => entry.title), ...threads.flatMap(({ threadSearch: found }) => threadNames(found))].filter(Boolean);
  let query = typedQuery(known);
  if (chance(12)) query = `>${query}`;
  const typed = query.startsWith(">") ? query.slice(1) : query;
  const matches = messageMatches(threads.map((thread) => thread.value));
  const ranked = search.rankMessageMatches(matches, (match) => threads.find((thread) => thread.value === match.thread)?.threadSearch, search.foldSearchQuery(typed), now, { withoutTitleMatches: true });
  const messages = ranked.map((match) => ({ ...threads.find((thread) => thread.value === match.thread), threadContentMatch: { source: match.source, snippet: "", query: typed.trim(), quality: match.quality } }));
  const lead = messages.find((message) => search.isMessageWordMatch(message.threadContentMatch.quality))?.value ?? null;
  const projectItems = list("project", 4);
  const settingItems = list("setting", 6);
  const found = logic.filterCommandPaletteGroups({
    activeGroups: inMenu ? menus[0].groups : root, query, isInSubmenu: inMenu, ...(query.trim() ? { allOptions: { rootGroups: root, nestedItems: logic.buildNestedSearchItems(actions, query) } } : {}),
    projectSearchItems: projectItems, settingsSearchItems: settingItems, threadSearchItems: threads, threadMessageItems: messages, leadingMessageValue: lead, now,
  }, mSource);
  const plain = ({ kind, value, title, searchTerms, secondary, disabled, threadSearch, groups }) => ({ value, title, words: searchTerms, secondary, disabled, thread: threadSearch, choices: kind === "submenu" ? groups[0].items.map(plain) : undefined });
  return {
    query, in_menu: inMenu, now, actions: actions.map(plain), threads: threads.map(plain), projects: projectItems.map(plain), settings: settingItems.map(plain), matches, lead, ranked: ranked.map((match) => match.thread),
    found: found.map((group) => [group.label, group.items.map((entry) => [entry.value, entry.title, entry.matchHint ? `${entry.matchHint.label}: ${entry.matchHint.text} ${entry.matchHint.ranges.map(({ start, end }) => `${start}-${end}`).join(" ")}` : ""])]),
  };
}, 4));

const folderNames = ["src", "Projects", "projects", "My App", "my-app", "my_app", ".config", "Café", "Cafe\u0301", "Übung", "Straße", "привет", "a", "rs3", "rs3-native", "RS3", "con", "x.git", "..", ".", "node_modules"];
const somePath = () => {
  const windows = chance(4);
  const mark = windows ? pick(["\\", "\\", "/"]) : "/";
  const root = windows ? pick(["C:\\", "d:/", "C:", "\\\\server\\share\\", "\\\\server"]) : pick(["/", "/home/me/", "~/", "./", "../", "//host/share/", "///", "", "~", "Work/"]);
  return root + Array.from({ length: roll(4) }, () => pick(folderNames)).join(mark) + pick(["", "", mark, " "]);
};
const someUrl = () => pick([
  () => `${pick(["https://", "http://", "https://user:pw@", "ssh://git@", "git://", "file:///", "https://git.test:8443/"])}${pick(["gitlab.com", "git.test", "github.com"])}/${pick(["me", "group/sub"])}/${pick(folderNames)}${pick(["", ".git", "/", "?ref=x", "#top", "/-/merge_requests/3", "/-/tree/main"])}`,
  () => `git@${pick(["gitlab.com", "git.test"])}:${pick(["me", "group/sub"])}/${pick(folderNames)}${pick(["", ".git"])}`,
  () => `${pick(["me", "group-1", "-x"])}/${pick(["rs3", "a.b", "x.git"])}`, somePath, () => pick(["", "https://git.test", "git@host:"]),
])();
lines(path.join(folder ? `${folder}/palette` : palette, "paths.json"), many(() => {
  const [text, cwd, other, windows, url] = [somePath(), chance(2) ? somePath() : null, somePath(), chance(3), someUrl()];
  const platform = windows ? "Win32" : "Linux";
  const entries = [...new Set(Array.from({ length: roll(9) }, () => pick(folderNames) + pick(["", "", "-2"])))].map((name) => ({ name, fullPath: `/x/${name}` }));
  const start = chance(2) ? pick(folderNames).slice(0, 1 + roll(4)) : pick(["", "p", "caf", "CAFÉ", ".", "ma", "rs", "strass"]);
  const own = pick(folderNames);
  const [chosen, name] = [pick(folderNames.slice(0, 5).concat(own)), own + pick(["", " Ω 2", "!!"])];
  const browse = files.getFilesystemBrowsePath(text, platform);
  const [found, pinned] = [files.filterFilesystemBrowseEntries(entries, start), logic.filterPinnedBrowseEntries({ browseEntries: entries, filterQuery: start, pinnedDirectoryName: own, caseSensitive: !windows })];
  const named = (result) => [result.visibleEntries.map((entry) => entry.name), result.exactEntry?.name ?? null];
  return {
    text, cwd, other, windows, url, entries: entries.map((entry) => entry.name), start, own, chosen, name,
    is_path: browse.isBrowsing, browsed: browse.isBrowsing ? [browse.directoryPath, browse.filterQuery] : null, up: browse.isBrowsing && browse.canBrowseUp, parent: paths.getBrowseParentPath(text),
    below: paths.appendBrowsePathSegment(text, own), resolved: paths.resolveProjectPathForDispatch(text, cwd, platform), title: paths.inferProjectTitleFromPath(text), begin: projects.getAddProjectInitialQuery(text),
    same: rules.normalizeProjectPathForComparison(text) === rules.normalizeProjectPathForComparison(other), matching: named(found), pinned: named(pinned), complete: files.getFilesystemBrowseTabCompletion(found.visibleEntries, start),
    clone_url: projects.normalizePastedCloneUrl(url), clone_name: projects.getCloneDirectoryName(url), clone_tree: projects.getCloneDirectoryPath(url, true), clone_folder: projects.getCloneDestinationPath(text, own),
    destination: projects.getCloneDestinationBrowsePath({ browseDirectoryPath: text, selectedDirectoryName: chosen, cloneDirectoryName: own, caseSensitive: !windows }), slug: rules.newProjectFolderName(name),
  };
}));
