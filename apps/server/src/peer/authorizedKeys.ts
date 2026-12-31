import type { EnvironmentId, NodeGroupId, NodeGroupKey } from "@rs3/contracts";

/**
 * The lines rs3 owns in `~/.ssh/authorized_keys`, one per node, told apart by their comment. A
 * mistake here can lock the user out, so every other byte of the file stays as it is.
 */
const commentPrefix = (groupId: NodeGroupId) => `rs3-group:${groupId}:`;

// `restrict` first, so options a later OpenSSH adds are off as well.
export const authorizedLine = ({ groupId, environmentId, publicKey }: NodeGroupKey) =>
  `restrict,port-forwarding ${publicKey} ${commentPrefix(groupId)}${environmentId}`;

/** An environment ID that is one word of plain text, as it stands in key files and ssh options. */
export const isPlainEnvironmentId = (environmentId: EnvironmentId) =>
  /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/u.test(environmentId);

/**
 * One command that adds `line`, for the user to paste or rs3 to run over SSH: in any login shell,
 * once however often it runs. A file without a final newline gets the line without one as well, so
 * that taking the line out leaves the file as it was.
 */
export const authorizeCommand = (line: string) =>
  `sh -c 'umask 077; mkdir -p ~/.ssh && f=~/.ssh/authorized_keys && { grep -aqsxF "${line}" "$f" || if [ -s "$f" ] && [ "$(tail -c1 "$f" | wc -l)" -eq 0 ]; then printf "\\n%s" "${line}" >>"$f"; else echo "${line}" >>"$f"; fi; }'`;

/**
 * Takes `line` out again. What is left goes to a temporary file first, and its size has to be
 * exactly the old one less the lines taken out. Otherwise the user's file is not touched. Then it is
 * written over the file in place and the rest cut off last, so a full disk or a lost connection
 * leaves the user's own lines there.
 */
export const withdrawCommand = (line: string) =>
  `sh -c 'export LC_ALL=C; umask 077; f=~/.ssh/authorized_keys; [ -e "$f" ] || exit 0; found=$(grep -acxF "${line}" "$f"); case $? in 0) ;; 1) exit 0;; *) exit 1;; esac; t=$(mktemp) || exit 1; trap "rm -f \\"$t\\"" EXIT; old=$(wc -c <"$f") && ended=$(tail -c1 "$f" | wc -l) || exit 1; grep -avxF "${line}" "$f" >"$t"; [ $? -le 1 ] || exit 1; new=$(wc -c <"$t") || exit 1; [ "$new" -eq $((old + 1 - ended - found * ${line.length + 1})) ] || exit 1; [ "$new" -eq 0 ] || new=$((new - 1 + ended)); dd if="$t" of="$f" bs=1M conv=notrunc 2>/dev/null && truncate -s "$new" "$f"'`;

const addLines = (contents: string, lines: ReadonlyArray<string>) =>
  contents === "" || contents.endsWith("\n")
    ? contents + lines.map((line) => `${line}\n`).join("")
    : contents + lines.map((line) => `\n${line}`).join("");

const filterLines = (contents: string, keep: (line: string) => boolean) => {
  const kept = contents
    .split(/(?<=\n)/u)
    .filter((line) => keep(line.replace(/\n$/u, "")))
    .join("");
  return contents.endsWith("\n") ? kept : kept.replace(/\n$/u, "");
};

// All three take and give latin1, which keeps bytes that are no UTF-8, and leave the end of the
// file as it is, with or without a newline.

/** `contents` with `line` in it once. */
export const withLine = (contents: string, line: string) =>
  contents.split("\n").includes(line) ? contents : addLines(contents, [line]);

export const withoutLine = (contents: string, line: string) =>
  filterLines(contents, (held) => held !== line);

/**
 * `contents` with exactly `members` of the group let in. A member's line that the user has changed,
 * such as with a `from=` option, stays while its key does.
 */
export function withGroupMembers(
  contents: string,
  groupId: NodeGroupId,
  members: ReadonlyArray<Pick<NodeGroupKey, "environmentId" | "publicKey">>,
): string {
  const missing = new Map(members.map((member) => [member.environmentId as string, member]));
  const prefix = commentPrefix(groupId);
  const kept = filterLines(contents, (line) => {
    if (line.startsWith("#")) return true;
    const words = line.trimEnd().split(/\s+/u);
    const comment = words.at(-1) ?? "";
    if (words.length < 3 || !comment.startsWith(prefix)) return true;
    const environmentId = comment.slice(prefix.length);
    if (missing.get(environmentId)?.publicKey !== words.slice(-3, -1).join(" ")) return false;
    return missing.delete(environmentId);
  });
  return addLines(
    kept,
    [...missing.values()].map(({ environmentId, publicKey }) =>
      authorizedLine({ groupId, environmentId, publicKey }),
    ),
  );
}
