import type { PullRequestChangeBreakdown } from "@rs3/contracts";
import { summarizeChangedFiles } from "@rs3/shared/changedFileKind";
import type { ProviderFileStats } from "@rs3/source-control-core/server/PullRequestProvider";

export function toChangeBreakdown(stats: ProviderFileStats): PullRequestChangeBreakdown {
  if (stats.truncated) return null;
  return summarizeChangedFiles(stats.files);
}
