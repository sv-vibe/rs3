import { PROVIDER_DISPLAY_NAMES, type ServerProvider } from "@t3tools/contracts";
import { foldSearchText } from "@t3tools/shared/path";
import { compareSemverVersions, parseSemver } from "@t3tools/shared/semver";
import { mSource, msg } from "gt-i18n";
import { formatConjunctionList } from "./listFormat.ts";
import type { M } from "gt-i18n";

function withV(version: string): string {
  return version.startsWith("v") ? version : `v${version}`;
}

type UpdateRequiredProvider = Pick<
  ServerProvider,
  "driver" | "updateRequiredModels" | "versionAdvisory"
>;

function matchingUpdateRequiredModels(provider: UpdateRequiredProvider, searchQuery: string) {
  const query = foldSearchText(searchQuery.trim());
  return (provider.updateRequiredModels ?? []).filter(
    (model) =>
      query.length === 0 ||
      foldSearchText(model.name).includes(query) ||
      foldSearchText(model.slug).includes(query),
  );
}

function highestMinVersion(models: ReadonlyArray<{ readonly minVersion: string }>): string {
  return models
    .map((model) => model.minVersion)
    .reduce((highest, version) =>
      compareSemverVersions(version, highest) > 0 ? version : highest,
    );
}

function channelLatestVersionBelow(
  provider: UpdateRequiredProvider,
  minVersion: string,
): string | null {
  const latestVersion = provider.versionAdvisory?.latestVersion;
  return latestVersion &&
    parseSemver(latestVersion) &&
    parseSemver(minVersion) &&
    compareSemverVersions(latestVersion, minVersion) < 0
    ? latestVersion
    : null;
}

/** True when the provider's own update cannot reach the version its update-required models need. */
export function providerUpdateChannelLags(
  provider: UpdateRequiredProvider,
  searchQuery = "",
): boolean {
  const models = matchingUpdateRequiredModels(provider, searchQuery);
  return (
    models.length > 0 && channelLatestVersionBelow(provider, highestMinVersion(models)) !== null
  );
}

export function formatProviderUpdateRequiredNotice(
  provider: UpdateRequiredProvider,
  searchQuery = "",
  resolve: M = mSource,
  locale = "en",
): string | null {
  const models = matchingUpdateRequiredModels(provider, searchQuery);
  if (models.length === 0) return null;
  const minVersion = highestMinVersion(models);
  const providerName = PROVIDER_DISPLAY_NAMES[provider.driver] ?? provider.driver;
  const version = withV(minVersion);
  const names = formatConjunctionList(
    models.map((model) => model.name),
    locale,
    resolve,
  );
  const latestVersion = channelLatestVersionBelow(provider, minVersion);
  if (latestVersion)
    return resolve(
      msg`Using ${{ names }} requires ${{ providerName }} ${{ version }} or newer, but the newest this install can update to is ${{ latestVersion: withV(latestVersion) }}. Install ${{ providerName }} another way or wait for a newer release.`,
    );
  return resolve(msg`Update ${{ providerName }} to ${{ version }} or newer to use ${{ names }}.`);
}
