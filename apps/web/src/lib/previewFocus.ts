const PANEL_FIND_EVENT = "t3code:panel-find";

/** Whether focus is in the right panel. `doc` is the window to ask about: each thread pop-out has its own focus. */
export function isPreviewFocused(doc: Document = document): boolean {
  const activeElement = doc.activeElement;
  if (!(activeElement instanceof HTMLElement)) return false;
  if (!activeElement.isConnected) return false;
  // A side chat shares the right panel but is a chat, not a preview.
  return (
    activeElement.closest("[data-preview-panel-mode]") !== null &&
    activeElement.closest("[data-side-chat-pane]") === null
  );
}

export function isPanelFindAvailable(): boolean {
  const panel = document.activeElement?.closest("[data-preview-panel-mode]");
  if (!panel) return false;
  return Array.from(panel.querySelectorAll("[data-panel-find-responder]")).some(
    (responder) => responder.getClientRects().length > 0,
  );
}

/** Asks the right panel of this window for its find. */
export function dispatchPanelFind(): void {
  window.dispatchEvent(new Event(PANEL_FIND_EVENT));
}

export function subscribePanelFind(listener: () => void, view: Window): () => void {
  view.addEventListener(PANEL_FIND_EVENT, listener);
  return () => view.removeEventListener(PANEL_FIND_EVENT, listener);
}
