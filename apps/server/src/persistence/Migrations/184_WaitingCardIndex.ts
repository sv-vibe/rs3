import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

/** Requests to move a thread wait for the user as link cards do, so one index serves both. */
export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;

  yield* sql`DROP INDEX IF EXISTS orchestration_v2_projection_turn_items_waiting_link_idx`;
  // Keep this predicate aligned with ProjectionStore's waiting card query.
  yield* sql`
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_turn_items_waiting_card_idx
    ON orchestration_v2_projection_turn_items(thread_id, updated_at DESC, turn_item_id DESC)
    WHERE type IN ('link_request', 'handoff_request') AND status = 'waiting'
  `;
});
