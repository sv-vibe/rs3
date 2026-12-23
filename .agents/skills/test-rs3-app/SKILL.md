---
name: test-rs3-app
description: Test rs3's web and desktop UI in a browser against isolated development state. Use for browser verification, browser pairing recovery, and test fixtures.
---

# Test Rs3 web and desktop

Use the browser automation your own tools offer. If you have none, say so rather
than installing one.

## Start the app

Reuse this task's healthy dev server. Otherwise run `vp run dev` from the
repository root and retain its terminal session. Use the worktree's ignored
`.rs3` state and read the actual ports and pairing URL from the dev-runner output.
Never run against `~/.rs3/userdata` or set `VITE_HTTP_URL` or `VITE_WS_URL`.

Test with meaningful project and thread data. Read
[references/sqlite-fixtures.md](references/sqlite-fixtures.md) only when
inspecting or seeding SQLite. Stop the test server before direct fixture writes.

## Drive agent turns

Use OpenCode on PATH with a local OpenAI-compatible model server. See
[Scenarios](../../../docs/internals/15_testing.md#scenarios) for the real-app test setup.

## Open the app

Navigate to the complete startup pairing URL once. If the token was consumed or
expired, run `node apps/server/src/bin.ts pair` for a fresh one. Keep using the
same tab.

## Verify and retain

Exercise the affected flow and capture the state that proves it works. Actually
look at the rendered result and think as a user using the feature—check layout,
visual hierarchy, alignment, and end-to-end flow—and iterate on anything that
feels awkward or unfinished until you are satisfied before handing back. Keep
the server and its state available while the user inspects or iterates.
An assistant turn ending is not teardown. Stop only processes you started,
using retained terminal sessions or captured PIDs.
