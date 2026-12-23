// The copy is English, so a host in another language must not put its month names inside it.
// An English host keeps its own region's formats.
const formattingLocale = /^en(?:-|$)/i.test(globalThis.navigator?.language ?? "")
  ? undefined
  : "en";

export function getFormattingLocale(): string | undefined {
  return formattingLocale;
}
