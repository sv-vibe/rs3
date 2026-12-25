import "./i18n/initializeI18n";
import "@fontsource-variable/inter";
import "./index.css";

import { binaryPreviewKind, filePreviewKind, officePreviewKind } from "@rs3/shared/filePreview";
import { lazy, Suspense, useEffect, useState } from "react";
import ReactDOM from "react-dom/client";

import { BinaryFilePreview } from "./components/files/BinaryFilePreview";
import { FileSurfaceFailure, FileSurfaceLoading } from "./components/files/fileSurfaceChrome";
import { FontFilePreview } from "./components/files/FontFilePreview";
import { MermaidFilePreview } from "./components/files/MermaidFilePreview";
import { OfficeFilePreview } from "./components/files/OfficeFilePreview";
import { SharedTooltipProvider } from "./components/ui/shared-tooltip";
import { I18nProvider } from "./i18n/I18nProvider";
import { AppAtomRegistryProvider } from "./rpc/atomRegistry";

const PdfViewer = lazy(() => import("./components/files/PdfViewer"));

/**
 * One file for the web view of a native client, which has no session here. The client passes the
 * signed URL of that file in the fragment, so it reaches neither the server's log nor a referrer.
 */
const request = new URLSearchParams(window.location.hash.slice(1));
window.history.replaceState(null, "", window.location.pathname);
const src = request.get("src") ?? "";
const name = request.get("name") ?? "";
const isLocalFile = request.get("local") === "1";
document.documentElement.classList.toggle("dark", request.get("theme") === "dark");
document.title = name || "rs3";

function MermaidFile() {
  const [text, setText] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  // oxlint-disable-next-line rs3/no-unreasoned-state-sync -- downloads the diagram's source once
  useEffect(() => {
    void fetch(src)
      .then((response) => (response.ok ? response.text() : Promise.reject(new Error())))
      .then(setText, () => setFailed(true));
  }, []);
  if (failed) return <FileSurfaceFailure message="Could not load this file." />;
  return text === null ? <FileSurfaceLoading /> : <MermaidFilePreview text={text} />;
}

// The client shows its window once this page answers; an older server sends the whole app instead.
const client = (window as { ipc?: { postMessage(text: string): void } }).ipc;
// oxlint-disable-next-line unicorn/require-post-message-target-origin -- the web view's own bridge, not window.postMessage
client?.postMessage("rs3-viewer");

function Viewer() {
  const file = { name, mimeType: "application/octet-stream" };
  const office = officePreviewKind(file);
  const binary = binaryPreviewKind(file);
  const kind = filePreviewKind(file);
  if (!src.startsWith("/api/assets/")) return <FileSurfaceFailure message="No file to show." />;
  if (kind === "pdf") return <PdfViewer src={src} title={name} isLocalFile={isLocalFile} />;
  if (office)
    return <OfficeFilePreview src={src} name={name} kind={office} isLocalFile={isLocalFile} />;
  if (binary)
    return <BinaryFilePreview src={src} name={name} kind={binary} isLocalFile={isLocalFile} />;
  if (kind === "font") return <FontFilePreview src={src} name={name} />;
  if (kind === "mermaid") return <MermaidFile />;
  if (kind === "audio")
    return <audio src={src} aria-label={name} controls className="m-auto w-4/5" />;
  if (kind === "video")
    return <video src={src} aria-label={name} controls className="min-h-0 flex-1 bg-black" />;
  return <FileSurfaceFailure message="No preview for this file." />;
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <I18nProvider>
    <AppAtomRegistryProvider>
      <SharedTooltipProvider>
        <main className="flex h-dvh flex-col overflow-hidden bg-background text-foreground">
          <Suspense fallback={<FileSurfaceLoading />}>
            <Viewer />
          </Suspense>
        </main>
      </SharedTooltipProvider>
    </AppAtomRegistryProvider>
  </I18nProvider>,
);
