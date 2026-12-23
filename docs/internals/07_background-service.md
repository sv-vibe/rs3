# Background service

The [service launcher](../../apps/server/src/serviceLauncher.ts) runs the pinned server version
selected by `rs3 service install`. The selection survives restarts and does not depend on PATH, a
moving package tag, or an npm cache entry. Preflight checks the launcher protocol and database
migration history before installation publishes the selection.

A service state file written by an older launcher can contain a pending rollback. If the rollback
marker exists, the previous launcher must finish restoring its snapshot before the new package
can start or reinstall the service.

## Recovering interrupted threads

- On startup, retire effects tied to the lost process before admitting new work.
- Persist restart-continuation intent in the durable outbox and wait for activation before running
  it so slow providers never delay command readiness.
- Cap consecutive crash recoveries per unfinished turn so a crashing turn cannot loop forever.
- Never auto-continue a turn that is archived, settled, snoozed, user-stopped, or waiting on a
  blocking user action (approval, question, or secret).
