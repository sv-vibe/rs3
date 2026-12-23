import { describe, expect, it } from "vite-plus/test";

import type { ComposerFileAttachment } from "../../composerDraftStore";
import { fileContextReference } from "../../lib/composerContextRecords";
import {
  reconcileAttachmentContextReferences,
  type RetainedAttachmentContextPayloads,
} from "./composerContextUndo";

const binary = new File(["notes"], "notes.txt", { type: "text/plain" });
const file = {
  type: "file",
  id: "file-1",
  name: "notes.txt",
  mimeType: "text/plain",
  sizeBytes: binary.size,
  file: binary,
} satisfies ComposerFileAttachment;

describe("reconcileAttachmentContextReferences", () => {
  it("restores a file after its deleted chip comes back through undo", () => {
    const retained: RetainedAttachmentContextPayloads = {
      files: new Map(),
      restoredQueuedImageIds: new Set(),
    };
    const removed = reconcileAttachmentContextReferences({
      referencedContextIds: new Set(),
      files: [file],
      retained,
    });
    expect(removed.filesToRemove).toEqual(["file-1"]);

    const restored = reconcileAttachmentContextReferences({
      referencedContextIds: new Set([fileContextReference(file).contextId]),
      files: [],
      fromHistory: true,
      retained,
    });
    expect(restored.filesToRestore).toEqual([file]);
  });
});
