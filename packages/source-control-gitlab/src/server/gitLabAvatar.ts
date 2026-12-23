/** GitLab answers gravatar.com links by default; loading one sends an email hash outside the network. */
export function gitLabAvatarUrl(raw: string | null | undefined): string | null {
  const url = raw?.trim() ?? "";
  if (url.length === 0) return null;
  const host = URL.parse(url)?.hostname ?? "";
  return host === "gravatar.com" || host.endsWith(".gravatar.com") ? null : url;
}
