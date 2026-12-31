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
 * once however often it runs, and on a line of its own even when the file ends without one.
 */
export const authorizeCommand = (line: string) =>
  `sh -c 'umask 077; mkdir -p ~/.ssh && f=~/.ssh/authorized_keys && { grep -qsxF "${line}" "$f" || { [ ! -s "$f" ] || [ -z "$(tail -c1 "$f")" ] || echo >>"$f"; echo "${line}" >>"$f"; }; }'`;

/**
 * Takes `line` out again. Writes over the file in place and shortens it last, so a full disk or a
 * lost connection leaves the user's own lines there.
 */
export const withdrawCommand = (line: string) =>
  `sh -c 'export LC_ALL=C; f=~/.ssh/authorized_keys; grep -qsxF "${line}" "$f" || exit 0; new=$(grep -vxF "${line}" "$f"; echo x); new=\${new%x}; printf %s "$new" | dd of="$f" conv=notrunc 2>/dev/null && truncate -s "$(printf %s "$new" | wc -c)" "$f"'`;

/**
 * `contents` with exactly `members` of the group let in. A member's line that the user has changed,
 * such as with a `from=` option, stays while its key does. Pass and write it as latin1, which keeps
 * bytes that are no UTF-8.
 */
export function withGroupMembers(
  contents: string,
  groupId: NodeGroupId,
  members: ReadonlyArray<Pick<NodeGroupKey, "environmentId" | "publicKey">>,
): string {
  const missing = new Map(members.map((member) => [member.environmentId as string, member]));
  const prefix = commentPrefix(groupId);
  const kept = contents.split(/(?<=\n)/u).filter((line) => {
    if (line.startsWith("#")) return true;
    const words = line.trimEnd().split(/\s+/u);
    const comment = words.at(-1) ?? "";
    if (words.length < 3 || !comment.startsWith(prefix)) return true;
    const environmentId = comment.slice(prefix.length);
    if (missing.get(environmentId)?.publicKey !== words.slice(-3, -1).join(" ")) return false;
    return missing.delete(environmentId);
  });
  let next = kept.join("");
  if (missing.size > 0 && next !== "" && !next.endsWith("\n")) next += "\n";
  for (const { environmentId, publicKey } of missing.values()) {
    next += `${authorizedLine({ groupId, environmentId, publicKey })}\n`;
  }
  return next;
}
