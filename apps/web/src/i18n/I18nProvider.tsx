import { GTProvider } from "gt-react";
import type { ReactNode } from "react";

import { getFormattingLocale } from "./runtime";

export const useFormattingLocale = getFormattingLocale;

export function I18nProvider({ children }: { readonly children: ReactNode }) {
  return <GTProvider>{children}</GTProvider>;
}
