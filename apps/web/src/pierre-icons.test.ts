import { assert, describe, it } from "vite-plus/test";

import { RS3_PIERRE_ICONS } from "./pierre-icons";

describe("Pierre file icons", () => {
  it("ships every custom icon referenced by the extended resolver", () => {
    const customIconNames = new Set(
      [
        ...Object.values(RS3_PIERRE_ICONS.byFileName),
        ...Object.values(RS3_PIERRE_ICONS.byFileExtension),
      ].filter((name) => name.startsWith("rs3-")),
    );
    for (const iconName of customIconNames) {
      assert.include(RS3_PIERRE_ICONS.spriteSheet, `id="${iconName}"`);
    }
  });
});
