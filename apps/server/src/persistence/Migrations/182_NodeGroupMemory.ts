import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

/** What a node has to remember about groups it is not in. */
export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;

  // Groups it left or was removed from. A member that has not heard of it still names this node.
  yield* sql`
    CREATE TABLE IF NOT EXISTS node_groups_left (
      group_id TEXT PRIMARY KEY,
      left_at TEXT NOT NULL
    )
  `;

  // Keys an app brought, whose lines stand in \`authorized_keys\` until the group is joined or they expire.
  yield* sql`
    CREATE TABLE IF NOT EXISTS node_group_pending_keys (
      group_id TEXT NOT NULL,
      environment_id TEXT NOT NULL,
      public_key TEXT NOT NULL,
      expires_at TEXT NOT NULL,
      PRIMARY KEY (group_id, environment_id, public_key)
    )
  `;
});
