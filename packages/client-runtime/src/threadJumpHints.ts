import { type ClockStore } from "./clock.ts";

/** Whether the thread jump hints show: the jump modifier alone held past the delay. */
export interface ThreadJumpHints extends ClockStore<boolean> {
  /** Native key capture reports the jump modifier pressed on its own, or let go. */
  readonly setModifierHeld: (held: boolean) => void;
  /**
   * The row keys the jump shortcuts open, in order. While the hints show, this is the order at
   * their first read, so incoming activity cannot move a number off the row it labels.
   */
  readonly order: (liveKeys: ReadonlyArray<string>) => ReadonlyArray<string>;
}
