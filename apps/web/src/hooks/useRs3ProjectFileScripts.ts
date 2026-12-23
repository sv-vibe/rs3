import {
  RS3_PROJECT_FILE_NAME,
  type EnvironmentId,
  type Rs3ProjectFile,
  type Rs3ProjectFileScript,
} from "@rs3/contracts";
import { parseRs3ProjectFile } from "@rs3/shared/rs3ProjectFile";

import { useProjectFileQuery } from "~/components/files/projectFilesQueryState";

const NO_SCRIPTS: ReadonlyArray<Rs3ProjectFileScript> = [];

export interface Rs3ProjectFileState {
  status: "loading" | "missing" | "invalid" | "valid";
  file: Rs3ProjectFile | null;
  scripts: ReadonlyArray<Rs3ProjectFileScript>;
  refresh: () => void;
}

export function useRs3ProjectFileState(
  environmentId: EnvironmentId,
  cwd: string | null,
): Rs3ProjectFileState {
  const query = useProjectFileQuery(environmentId, cwd ?? "", RS3_PROJECT_FILE_NAME, cwd !== null);
  const contents = query.data && !query.data.truncated ? query.data.contents : null;
  const isPending = query.isPending;
  const refresh = query.refresh;
  if (contents === null) {
    return {
      status: isPending ? "loading" : "missing",
      file: null,
      scripts: NO_SCRIPTS,
      refresh,
    } as const;
  }
  const file = parseRs3ProjectFile(contents);
  if (file === null) {
    return { status: "invalid", file: null, scripts: NO_SCRIPTS, refresh } as const;
  }
  return { status: "valid", file, scripts: file.scripts ?? NO_SCRIPTS, refresh } as const;
}
