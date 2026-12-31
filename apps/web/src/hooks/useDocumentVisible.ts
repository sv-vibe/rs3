import { useSyncExternalStore } from "react";

function subscribe(onStoreChange: () => void): () => void {
  document.addEventListener("visibilitychange", onStoreChange);
  return () => document.removeEventListener("visibilitychange", onStoreChange);
}

const read = () => document.visibilityState !== "hidden";

/** Whether this page can be seen, for reads that repeat only while someone may look. */
export const useDocumentVisible = (): boolean => useSyncExternalStore(subscribe, read, () => true);
