import {
  RS3_PROJECT_FILE_NAME,
  type EnvironmentId,
  type ProjectReadFileResult,
  type Rs3ProjectFile,
} from "@rs3/contracts";
import { parseRs3ProjectFile } from "@rs3/shared/rs3ProjectFile";
import { executeAtomQuery } from "@rs3/client-runtime/state/runtime";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";

import {
  getProjectFileQueryAtom,
  resolveProjectFileQueryData,
} from "~/components/files/projectFilesQueryState";
import { appAtomRegistry } from "~/rpc/atomRegistry";

function toRs3ProjectFile(
  environmentId: EnvironmentId,
  workspaceRoot: string,
  result: ProjectReadFileResult | null,
): Rs3ProjectFile | null {
  const data = resolveProjectFileQueryData(
    environmentId,
    workspaceRoot,
    RS3_PROJECT_FILE_NAME,
    result,
  );
  if (data === null || data.exists === false || data.truncated) return null;
  return parseRs3ProjectFile(data.contents);
}

// Matches the destination read bound used when a draft changes project or machine.
const REFRESH_WAIT_MS = 5_000;

export async function readRs3ProjectFile(
  environmentId: EnvironmentId,
  workspaceRoot: string,
  signal?: AbortSignal,
): Promise<Rs3ProjectFile | null> {
  const query = getProjectFileQueryAtom(environmentId, workspaceRoot, RS3_PROJECT_FILE_NAME);
  const current = appAtomRegistry.get(query);
  // A refresh that fails, or stalls on a reconnecting host, keeps the last file read.
  const lastRead = Option.getOrNull(AsyncResult.value(current));
  const refreshWait = AbortSignal.timeout(REFRESH_WAIT_MS);
  const result = await executeAtomQuery(appAtomRegistry, query, {
    // This read settles on a cached failure and unmounts before revalidate-on-mount can retry it.
    refresh: AsyncResult.isFailure(current) && !current.waiting,
    reportDefect: false,
    reportFailure: false,
    signal:
      lastRead === null ? signal : AbortSignal.any(signal ? [signal, refreshWait] : [refreshWait]),
  });
  return toRs3ProjectFile(
    environmentId,
    workspaceRoot,
    result._tag === "Success" ? result.value : lastRead,
  );
}

/** The project's settled rs3.json, or `undefined` while none has loaded or a refresh is in flight. */
export function peekRs3ProjectFile(
  environmentId: EnvironmentId,
  workspaceRoot: string,
): Rs3ProjectFile | null | undefined {
  const result = appAtomRegistry.get(
    getProjectFileQueryAtom(environmentId, workspaceRoot, RS3_PROJECT_FILE_NAME),
  );
  return AsyncResult.isSuccess(result) && !result.waiting
    ? toRs3ProjectFile(environmentId, workspaceRoot, result.value)
    : undefined;
}
