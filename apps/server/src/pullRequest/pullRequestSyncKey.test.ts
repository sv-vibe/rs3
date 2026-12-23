import { ProjectId } from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import { pullRequestSyncKey } from "./pullRequestSyncKey.ts";

describe("pullRequestSyncKey", () => {
  const reference = { projectId: ProjectId.make("project"), repository: "web", number: 7 };
  it("normalizes complete hosted aliases without requiring a checkout", () => {
    expect(
      pullRequestSyncKey({
        ...reference,
        host: "altssh.gitlab.com",
        repository: "project/web",
      }),
    ).toEqual({ host: "gitlab.com", repository: "project/web", number: 7 });
    expect(
      pullRequestSyncKey({ ...reference, host: "gitlab.com", repository: "acme/web" }),
    ).toEqual({ host: "gitlab.com", repository: "acme/web", number: 7 });
    expect(pullRequestSyncKey(reference)).toBeNull();
  });
});
