import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

/**
 * Links and the group a node is in. `peer_environment_links` stays behind unread: its rows are
 * links by URL from before node groups, whose sessions must not work again.
 */
export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;

  // The session token is in the server secret store under `secret_name`, which is unique to each
  // link, so a row names its own token even when two links to one environment race.
  yield* sql`
    CREATE TABLE IF NOT EXISTS node_links (
      environment_id TEXT PRIMARY KEY,
      label TEXT NOT NULL,
      ssh_address TEXT NOT NULL,
      secret_name TEXT NOT NULL,
      linked_at TEXT NOT NULL,
      expires_at TEXT NOT NULL,
      last_reached_at TEXT,
      last_error TEXT
    )
  `;

  // A node is in one group at most, so this holds one row: the whole group as members send it.
  yield* sql`
    CREATE TABLE IF NOT EXISTS node_group (
      singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
      group_json TEXT NOT NULL,
      updated_at TEXT NOT NULL
    )
  `;
});
