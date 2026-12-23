import * as Exit from "effect/Exit";
import * as Schema from "effect/Schema";

import { Rs3ProjectFile } from "@rs3/contracts";

import { fromLenientJson } from "./schemaJson.ts";

export const Rs3ProjectFileFromJson = fromLenientJson(Rs3ProjectFile);

const decodeRs3ProjectFile = Schema.decodeExit(Rs3ProjectFileFromJson);

export function parseRs3ProjectFile(contents: string): Rs3ProjectFile | null {
  const decoded = decodeRs3ProjectFile(contents);
  return Exit.isSuccess(decoded) ? decoded.value : null;
}
