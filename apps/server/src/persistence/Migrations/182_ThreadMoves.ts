import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

/**
 * `thread_moves` holds what arrived here from other nodes, by the move's id there: which thread it
 * became, and where it was before. The index is for the old copies whose progress is asked.
 */
export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;

  yield* sql`
    CREATE TABLE IF NOT EXISTS thread_moves (
      source_environment_id TEXT NOT NULL,
      handoff_id TEXT NOT NULL,
      thread_id TEXT NOT NULL,
      state TEXT NOT NULL,
      session_imported INTEGER NOT NULL DEFAULT 0,
      copies_json TEXT NOT NULL,
      sent_runtime_mode TEXT NOT NULL,
      runtime_mode TEXT NOT NULL,
      arrived_at TEXT NOT NULL,
      PRIMARY KEY (source_environment_id, handoff_id)
    )
  `;
  yield* sql`
    CREATE INDEX IF NOT EXISTS thread_moves_thread_id_idx ON thread_moves(thread_id, arrived_at)
  `;
  yield* sql`
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_threads_departed_idx
    ON orchestration_v2_projection_threads(thread_id)
    WHERE deleted_at IS NULL
      AND (CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.handoff.state') END)
        = 'departed'
  `;
});
