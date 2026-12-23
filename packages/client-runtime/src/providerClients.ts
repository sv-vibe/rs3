import { isProviderDriverKind, ProviderDriverKind } from "@rs3/contracts";
import { makeProviderClientRegistry } from "@rs3/provider-core/client";
import { modelShortName } from "@rs3/provider-core/modelShortName";
import { openCodeClient } from "@rs3/provider-opencode/client";

export const providerClients = makeProviderClientRegistry([openCodeClient]);

export function getProviderClient(driver: string | null | undefined) {
  return isProviderDriverKind(driver) ? providerClients.get(driver) : undefined;
}

export function resolveModelShortName(
  model: { readonly name: string; readonly shortName?: string | undefined },
  driverKind: ProviderDriverKind | null | undefined,
): string | undefined {
  if (model.shortName) return model.shortName;
  const families = driverKind ? providerClients.get(driverKind)?.modelFamilies : undefined;
  return modelShortName(model.name, families ?? []);
}
