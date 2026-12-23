import { mSource, msg, type M } from "gt-i18n";

const unsupportedHost = msg("Issues cannot be browsed for this host yet.");

export function issueTrackerDetailText(detail: string, resolve: M = mSource): string {
  return detail === mSource(unsupportedHost) ? resolve(unsupportedHost) : detail;
}
