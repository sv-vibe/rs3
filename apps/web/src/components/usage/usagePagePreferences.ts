import { UsageProviderKind } from "@t3tools/contracts";
import * as Schema from "effect/Schema";

import { getLocalStorageItem, setLocalStorageItem } from "../../hooks/useLocalStorage";

const STORAGE_KEY = "t3code:usage-page-preferences:v1";
const StoredPreferencesSchema = Schema.Struct({
  metric: Schema.Literals(["cost", "tokens", "limits"]),
  windowDays: Schema.Literals([1, 7, 30, 90]),
  hiddenProviders: Schema.optional(Schema.Array(UsageProviderKind)),
});
export type UsagePagePreferences = Omit<typeof StoredPreferencesSchema.Type, "metric"> & {
  readonly metric: "tokens" | "limits";
};

const DEFAULT_PREFERENCES: UsagePagePreferences = { metric: "limits", windowDays: 30 };

export function readUsagePagePreferences(): UsagePagePreferences {
  try {
    const stored = getLocalStorageItem(STORAGE_KEY, StoredPreferencesSchema);
    if (!stored) return DEFAULT_PREFERENCES;
    // Older builds saved a "cost" metric; tokens took its place.
    return { ...stored, metric: stored.metric === "limits" ? "limits" : "tokens" };
  } catch (error) {
    console.error("Could not read Usage page preferences.", error);
    return DEFAULT_PREFERENCES;
  }
}

export function saveUsagePagePreferences(preferences: UsagePagePreferences): void {
  try {
    setLocalStorageItem(STORAGE_KEY, preferences, StoredPreferencesSchema);
  } catch (error) {
    console.error("Could not save Usage page preferences.", error);
  }
}
