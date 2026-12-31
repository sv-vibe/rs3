import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

/**
 * `shared_id` names one project on every node that sees its folder; a deleted row keeps it, so the
 * project is not made here again. `shared_project_removals` holds those removed on all nodes, for
 * nodes that were away.
 */
export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;

  yield* sql`ALTER TABLE projection_projects ADD COLUMN shared_id TEXT`;
  yield* sql`
    CREATE INDEX IF NOT EXISTS projection_projects_shared_id_idx
    ON projection_projects(shared_id) WHERE shared_id IS NOT NULL
  `;
  yield* sql`
    CREATE TABLE IF NOT EXISTS shared_project_removals (
      shared_id TEXT PRIMARY KEY,
      removed_at TEXT NOT NULL
    )
  `;
});
