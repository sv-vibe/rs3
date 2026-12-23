// oxlint-disable-next-line effecttsgo/node-builtin-import -- reads one binary test fixture.
import * as NodeFS from "node:fs";
import JSZip from "jszip";
import { openRtf, openNotebook, openDocument } from "./extendedDocumentPreview";
import { unlockOpenDocument } from "./openDocumentEncryption";
import type { ScopedThreadRef } from "@rs3/contracts";
import { describe, expect, it, vi } from "vite-plus/test";
import { remapFileCommentAnnotations } from "./fileCommentAnnotations";
import { resolveEditorSelectedLineRange } from "./FileSelectionToolbar";
import {
  resolveFilePreviewPath,
  shouldShowFileExplorer,
  workspaceAssetResource,
} from "./filePreviewMode";

describe("file comment annotations", () => {
  it("keeps an annotation range attached when Pierre remaps its anchor line", () => {
    expect(
      remapFileCommentAnnotations([
        {
          lineNumber: 20,
          metadata: {
            entries: [
              {
                id: "comment-1",
                kind: "comment",
                startLine: 7,
                endLine: 16,
                text: "Keep this guarded.",
              },
            ],
          },
        },
      ]),
    ).toEqual([
      {
        lineNumber: 20,
        metadata: {
          entries: [
            {
              id: "comment-1",
              kind: "comment",
              startLine: 11,
              endLine: 20,
              text: "Keep this guarded.",
            },
          ],
        },
      },
    ]);
  });
});

describe("resolveFilePreviewPath", () => {
  it.each([
    ["/repo/project", null],
    ["/repo/project/src/main.ts", "/repo/project/src/main.ts"],
  ])("opens %s in the appropriate workspace surface", (path, expected) => {
    const relativePath = resolveFilePreviewPath(path, "/repo/project");
    expect(relativePath).toBe(expected);
    if (expected === null) {
      expect(
        shouldShowFileExplorer({ relativePath, explorerOpen: false, attachmentOpen: false }),
      ).toBe(true);
    }
  });
});

describe("workspaceAssetResource", () => {
  const input = {
    kind: "workspace-file" as const,
    threadRef: {
      environmentId: "env" as ScopedThreadRef["environmentId"],
      threadId: "thread-1" as ScopedThreadRef["threadId"],
    },
    workspaceRoot: "/repo",
    absolutePath: "/repo/docs/index.html",
  };

  // regression: #21067 images outside the workspace load through the host media resource
  it("serves a file outside the workspace as host media and keeps workspace files on workspace access", () => {
    expect(
      workspaceAssetResource({ ...input, absolutePath: "/tmp/screenshots/shot.png", draft: false }),
    ).toEqual({ _tag: "media-file", threadId: "thread-1", path: "/tmp/screenshots/shot.png" });
    expect(workspaceAssetResource({ ...input, draft: false })).toEqual({
      _tag: "workspace-file",
      threadId: "thread-1",
      path: "/repo/docs/index.html",
    });
  });

  it("names the workspace root for a draft, which the server cannot resolve from a thread", () => {
    expect(workspaceAssetResource({ ...input, draft: true })).toEqual({
      _tag: "draft-workspace-file",
      cwd: "/repo",
      path: "/repo/docs/index.html",
    });
    expect(
      workspaceAssetResource({ ...input, absolutePath: "/tmp/screenshots/shot.png", draft: true }),
    ).toEqual({ _tag: "draft-workspace-file", cwd: "/repo", path: "/tmp/screenshots/shot.png" });
  });
});

describe("document preview contents", () => {
  const bytes = (text: string) => new TextEncoder().encode(text).buffer;

  it("decodes rich text formatting and Unicode without showing hidden destinations", () => {
    const result = openRtf(
      bytes(
        String.raw`{\rtf1\ansi{\fonttbl{\f0 Hidden font;}}Hello \b bold\b0\par Unicode: \u945?{\*\unknown hidden\_\emspace\zwj}{\field{\*\fldinst HYPERLINK "https://example.com"}{\fldrslt visible}}}`,
      ),
    );
    expect(result.type).toBe("document");
    if (result.type !== "document") throw new Error("Expected document");
    const html = result.pages[0]!.html;
    expect(html.replaceAll(/<[^>]*>/g, "")).toBe("Hello boldUnicode: αvisible");
    expect(html).toContain("<strong>");
    expect(html).not.toContain("https:");
    const styled = openRtf(
      bytes(
        "{\\rtf1\\ansi\\b \\uc0\\u55357 \\u56960  Launch\\b0  \\i\\uc1\\u-10187?\\u-8904?\\i0}",
      ),
    );
    if (styled.type !== "document") throw new Error("Expected document");
    expect(styled.pages[0]!.html).toBe(
      "<p data-rtf-whitespace><strong>🚀 Launch</strong> <em>𝔸</em></p>",
    );
    const fallbacks = openRtf(bytes("{\\rtf1\\b\\uc1\\u-10179\\_\\uc0\\u-8576 }"));
    if (fallbacks.type !== "document") throw new Error("Expected document");
    expect(fallbacks.pages[0]!.html).toBe("<p data-rtf-whitespace><strong>🚀</strong></p>");
    const longFallback = openRtf(bytes(String.raw`{\rtf1\ansi\uc11\u945abcdefghijkZ}`));
    if (longFallback.type !== "document") throw new Error("Expected document");
    expect(longFallback.pages[0]!.html).toBe("<p data-rtf-whitespace>αZ</p>");
    const joined = openRtf(bytes(String.raw`{\rtf1\ansi kit 42-\zwnbo A}`));
    if (joined.type !== "document") throw new Error("Expected document");
    expect(joined.pages[0]!.html).toBe("<p data-rtf-whitespace>kit 42-\u2060A</p>");
    const escapedBreak = openRtf(bytes("{\\rtf1\\b A\\u66\\\nC\\par D}"));
    if (escapedBreak.type !== "document") throw new Error("Expected document");
    expect(escapedBreak.pages[0]!.html).toBe(
      "<p data-rtf-whitespace><strong>ABC</strong><br><strong>D</strong></p>",
    );
    const separators = openRtf(bytes(String.raw`{\rtf1\uc0 A\u8232 B\u8233 \pagebb C}`));
    if (separators.type !== "document") throw new Error("Expected document");
    expect(separators.pages.map((page) => page.html)).toEqual([
      "<p data-rtf-whitespace>A<br>B<br></p>",
      "<p data-rtf-whitespace>C</p>",
    ]);
    // \pard and \intbl can follow the lines they format, even past a hidden footnote.
    const lateTableProperties = openRtf(
      bytes(
        String.raw`{\rtf1\trowd\cellx2000\pard A\'0aB\line C{\v\footnote hidden}\intbl\par D\u10?E\cell\row F\'0a{\b G}\line H\pard\par}`,
      ),
    );
    if (lateTableProperties.type !== "document") throw new Error("Expected document");
    expect(lateTableProperties.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>A B C D E\t<br>F\n<strong>G</strong><br>H<br></p>",
    );
    // A nested group's own table state stays out of the lines around it, and a text box keeps its own.
    const nestedTableState = openRtf(
      bytes(
        String.raw`{\rtf1\trowd\pard\intbl A\line B{\pard}\cell\row\pard {\shp{\*\shpinst{\shptxt\pard C\line D}}}{\intbl E\cell\row}\par}`,
      ),
    );
    if (nestedTableState.type !== "document") throw new Error("Expected document");
    expect(nestedTableState.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>A B\t<br>C<br>DE\t<br><br></p>",
    );
    const textBoxParagraph = openRtf(
      bytes(String.raw`{\rtf1 A\line B{\shptxt inner\par}\intbl\cell\row}`),
    );
    if (textBoxParagraph.type !== "document") throw new Error("Expected document");
    expect(textBoxParagraph.pages[0]!.html).toBe("<p data-rtf-whitespace>A Binner<br>\t<br></p>");
    const boxPage = openRtf(
      bytes(String.raw`{\rtf1 A\line B{\shptxt C\page D\line E}F\line G\intbl\cell\row}`),
    );
    if (boxPage.type !== "document") throw new Error("Expected document");
    expect(boxPage.pages.map((page) => page.html)).toEqual([
      "<p data-rtf-whitespace>A<br>BC</p>",
      "<p data-rtf-whitespace>D<br>EF G\t<br></p>",
    ]);
    const unfinishedParagraph = openRtf(bytes(String.raw`{\rtf1 First\page Last\line}`));
    if (unfinishedParagraph.type !== "document") throw new Error("Expected document");
    expect(unfinishedParagraph.pages.map((page) => page.html)).toEqual([
      "<p data-rtf-whitespace>First</p>",
      "<p data-rtf-whitespace>Last<br></p>",
    ]);
    const underlines = openRtf(
      bytes(
        String.raw`{\rtf1\ansi{\ul single} {\uldb double\uldb0  plain} {\ulw words} {\uld dotted} {\ulwave wave} {\ulc1 color}}`,
      ),
    );
    if (underlines.type !== "document") throw new Error("Expected document");
    expect(underlines.pages[0]!.html).toBe(
      "<p data-rtf-whitespace><u>single</u> <u>double</u> plain <u>words</u> <u>dotted</u> <u>wave</u> color</p>",
    );
    const scripts = openRtf(
      bytes(
        String.raw`{\rtf1\ansi{\strike old} \strike on\strike0  off \striked1 dbl\striked0  plain x\super 2\nosupersub+H\sub 2\super+\nosupersub O {\sub scoped} \strike\super both\plain  reset}`,
      ),
    );
    if (scripts.type !== "document") throw new Error("Expected document");
    expect(scripts.pages[0]!.html).toBe(
      "<p data-rtf-whitespace><s>old</s> <s>on</s> off <s>dbl</s> plain x<sup>2</sup>+H<sub>2</sub><sup>+</sup>O <sub>scoped</sub> <sup><s>both</s></sup> reset</p>",
    );
    // Word starts each paragraph of a text box with \pard, even in a table cell.
    const cellTextBox = openRtf(
      bytes(
        String.raw`{\rtf1\ansi\trowd\cellx2000\cellx4000\pard\intbl Pears {\shp{\*\shpinst{\sp{\sn shapeType}{\sv 202}}{\shptxt\pard\plain Box one.\par \pard\plain Box two.}}}\cell 5\cell\row}`,
      ),
    );
    if (cellTextBox.type !== "document") throw new Error("Expected document");
    expect(cellTextBox.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>Pears Box one. Box two.\t5\t<br></p>",
    );
  });

  it("shows LibreOffice's Symbol and Wingdings list bullets, however the marker names its font", () => {
    const result = openRtf(
      bytes(
        String.raw`{\rtf1\ansi\deff4{\fonttbl{\f4 Calibri;}{\f6 Wingdings;}{\f8 Symbol;}}{\listtext\pard\plain \rtlch\af8 \ltrch\dbch\af8 \u61623\'3f\tab}one\par{\listtext\pard\plain  \u61607\'3f\tab}two\par{\listtext\pard\plain \f6 \u-3929\'3f\tab}three\par body \u61623\'3f}`,
      ),
    );
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>\u2022\tone<br> \u25aa\ttwo<br>\u25aa\tthree<br>body \uf0b7</p>",
    );
  });

  it("shows Word's own Symbol and Wingdings list bullets, written as symbol font bytes", () => {
    const result = openRtf(
      bytes(
        String.raw`{\rtf1\ansi\deff0{\fonttbl{\f0 Times New Roman;}{\f3\fcharset2 Symbol;}{\f10\fnil\fcharset2 Wingdings;}{\f11\fcharset0 Courier New;}}{\listtext\pard\plain \f3\loch\af3\hich\f3 \'b7\tab}one\par{\listtext\pard\plain \f11 o\tab}two\par{\listtext\pard\plain \f10\loch\af10\hich\f10 \'a7\tab}three\par body {\f3 \'b7}}`,
      ),
    );
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>\u2022\tone<br>o\ttwo<br>\u25aa\tthree<br>body \u00b7</p>",
    );
  });

  it("keeps unescaped high bytes in RTF list markers and text", () => {
    const source = String.raw`{\rtf1\ansi{\fonttbl{\f0 Arial;}{\f3\fcharset2 Symbol;}}{\listtext\f3 ${"\xb7"}\tab}one\par{\listtext\f0 ${"\x95"}\tab}two ${"\x80\xe9"}}`;
    const result = openRtf(Uint8Array.from(source, (char) => char.charCodeAt(0)).buffer);
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>\u2022\tone<br>\u2022\ttwo \u20ac\u00e9</p>",
    );
  });

  it("shows characters LibreOffice saved in the Symbol font as the symbols, not private-use boxes", () => {
    const result = openRtf(
      bytes(
        String.raw`{\rtf1\ansi\deff0{\fonttbl{\f0\froman\fprq2\fcharset0 Times New Roman;}{\f1\froman\fprq2\fcharset2{\*\panose 05050102010706020507}Symbol;}{\f6\fnil\fprq2\fcharset2 Wingdings;}}Angle {\rtlch\af7\ltrch\hich\af1\dbch\af7\loch\f1 \u-3999\'3f} = 5{\loch\f1 \u-3919\'b1}2 {\f1 \u-3968\'3f} {\f6 \u-3999\'3f}}`,
      ),
    );
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>Angle \u03b1 = 5\u00b12 \uf080 \uf061</p>",
    );
  });

  it("shows WordPad's Symbol list bullets, written in its older pntext markers", () => {
    const result = openRtf(
      bytes(
        String.raw`{\rtf1\ansi\deff0{\fonttbl{\f0\fswiss\fcharset0 Arial;}{\f1\fnil\fcharset2 Symbol;}}\pard{\pntext\f1\'B7\tab}{\*\pn\pnlvlblt\pnf1\pnindent0{\pntxtb\'B7}}\fi-720\li720 one\par{\pntext\f0 1.\tab}two\par}`,
      ),
    );
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe("<p data-rtf-whitespace>\u2022\tone<br>1.\ttwo<br></p>");
  });

  it("shows the characters Word saved as Symbol fields with an empty result", () => {
    const symbol = (code: string, result: string) =>
      String.raw`{\field{\*\fldinst SYMBOL ${code} \\s 12}{\fldrslt${result}}}`;
    const result = openRtf(
      bytes(
        String.raw`{\rtf1\ansi\deff0{\fonttbl{\f0 Times New Roman;}{\f3\fcharset2 Symbol;}}` +
          // Word wraps long lines inside the field code.
          String.raw`TdS ${symbol(String.raw`179 \\f "Symbol"`, String.raw`\f3\fs24`)} dQ, {\b ${symbol('109 \\\\f "S\r\nymbol"', String.raw`\f3\fs17`)}}-law, ` +
          // A result that writes its own character is not doubled, and hidden fields stay hidden.
          symbol(String.raw`179 \\f "Symbol"`, String.raw`\uc0\u8805`) +
          String.raw`{\v ${symbol(String.raw`98 \\f "Symbol"`, String.raw`\f3`)}} end}`,
      ),
    );
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>TdS \u2265 dQ, <strong>\u03bc</strong>-law, \u2265 end</p>",
    );
  });

  it("shows the text of LibreOffice placeholder fields saved as MACROBUTTON", () => {
    const result = openRtf(
      bytes(
        String.raw`{\rtf1\ansi Name: {\field{\*\fldinst MACROBUTTON  None ${"\r\n"} fill me}} {\field{\*\fldinst MACROBUTTON  None caf\u233\'e9 \u1048\'3f\u1084\'3f\u1103\'3f \u21517\'3f\u21069\'3f a \{b\} c\\d}} {\v{\field{\*\fldinst MACROBUTTON  None secret}}}{\field{\*\fldinst MACROBUTTON NoMacro [old]}{\fldrslt [shown]}}{\field{\*\fldinst MACROBUTTON NoMacro}{\fldrslt  once}}\par}`,
      ),
    );
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p data-rtf-whitespace>Name: fill me caf\u00e9 \u0418\u043c\u044f \u540d\u524d a {b} c\\d [shown] once<br></p>",
    );
  });

  it("shows the chosen entry of an RTF drop-down form field that caches no result", () => {
    const field = (form: string, result: string) =>
      String.raw`{\field{\*\fldinst { FORMDROPDOWN {\*\formfield{\fftype2${form}}}}}{\fldrslt ${result}}}`;
    const html = (source: string) => {
      const result = openRtf(bytes(String.raw`{\rtf1\ansi ${source}\par}`));
      if (result.type !== "document") throw new Error("Expected document");
      return result.pages[0]!.html;
    };
    expect(
      html(
        [
          `Colour ${field(String.raw`\ffhaslistbox1\ffres1{\*\ffl Red}{\*\ffl Gr\'fcn}`, "{}")}`,
          `size ${field(String.raw`\ffres25\ffdefres1{\*\ffl Small}{\*\ffl Large}`, "")}`,
          `cached ${field(String.raw`\ffres0{\*\ffl Old}{\*\ffl New}`, String.raw`{\b New}`)}`,
          `hidden {\\v${field(String.raw`\ffres0{\*\ffl secret}`, "")}}end`,
        ].join(", "),
      ),
    ).toBe(
      "<p data-rtf-whitespace>Colour Grün, size Large, cached <strong>New</strong>, hidden end<br></p>",
    );
    // A damaged length in the cached result is reported, as it is outside a drop-down field.
    expect(() => html(field(String.raw`\ffres0{\*\ffl Red}`, String.raw`\bin-6 `))).toThrow(
      expect.objectContaining({ code: "rtf-binary-data" }),
    );
  });

  it("shows RTF runs that star their character style unless the style hides them", () => {
    const html = (source: string) => {
      const result = openRtf(bytes(source));
      if (result.type !== "document") throw new Error("Expected document");
      return result.pages[0]!.html;
    };
    // OpenOffice and StarWriter write `\*\csN` inside a text run, not only in the stylesheet.
    expect(
      html(
        String.raw`{\rtf1\ansi{\stylesheet{\*\cs7\b Strong;}}\pard\plain Payment due {\loch\i0\b0\*\cs7\cf0 within 14 days}.{\*\csother skipped}\par}`,
      ),
    ).toBe("<p data-rtf-whitespace>Payment due within 14 days.<br></p>");
    expect(
      html(
        String.raw`{\rtf1\ansi{\stylesheet{\*\cs8\v Hidden;}{\*\cs9\deleted Deleted;}{\*\cs10\sbasedon8 Based;}{\*\cs11\sbasedon8\v0 Shown;}}Total: {\*\cs8 draft }{\*\cs9 $500 }{\*\cs10 note }{\cs8\v0 $700}{\*\cs11  net}\cs8{ gone}\cs7 .}`,
      ),
    ).toBe("<p data-rtf-whitespace>Total: $700 net.</p>");
  });

  it("decodes Mac Cyrillic RTF text with the Microsoft CP10007 mapping", () => {
    const macCyrillic = String.raw`\'8f\'f0\'e8 \'a2\'b6\'ff`;
    for (const source of [
      String.raw`{\rtf1\ansi\ansicpg10007 ${macCyrillic}}`,
      String.raw`{\rtf1\ansi{\fonttbl{\f0\fcharset89 Mac;}}\f0 ${macCyrillic}}`,
      String.raw`{\rtf1\ansi{\fonttbl{\f0\cpg10007 Mac;}}\f0 ${macCyrillic}}`,
    ]) {
      const result = openRtf(bytes(source));
      if (result.type !== "document") throw new Error("Expected document");
      expect(result.pages[0]!.html).toBe("<p data-rtf-whitespace>При ¢∂¤</p>");
    }
  });

  it("decodes KOI8-R and KOI8-U RTF text from document and font code pages", () => {
    for (const [source, text] of [
      [String.raw`{\rtf1\ansi\ansicpg20866 \'f0\'d2\'c9}`, "При"],
      [String.raw`{\rtf1\ansi{\fonttbl{\f0\cpg20866 K;}}\f0 \'f0\'d2\'c9}`, "При"],
      [String.raw`{\rtf1\ansi\ansicpg21866 \'a6\'a7}`, "ії"],
      [String.raw`{\rtf1\ansi{\fonttbl{\f0\cpg21866 K;}}\f0 \'a6\'a7}`, "ії"],
    ] as const) {
      const result = openRtf(bytes(source));
      if (result.type !== "document") throw new Error("Expected document");
      expect(result.pages[0]!.html).toBe(`<p data-rtf-whitespace>${text}</p>`);
    }
  });

  it("decodes DOS PC-8 (437) and PC-850 RTF text like LibreOffice", () => {
    const dos = String.raw`R\'82sum\'82: Price 10\'9b`;
    for (const [source, text] of [
      [String.raw`{\rtf1\pc ${dos}}`, "Résumé: Price 10¢"],
      [String.raw`{\rtf1\ansi\ansicpg437 ${dos}}`, "Résumé: Price 10¢"],
      [String.raw`{\rtf1\pca ${dos}}`, "Résumé: Price 10ø"],
      [String.raw`{\rtf1\ansi\ansicpg850 ${dos}}`, "Résumé: Price 10ø"],
      [String.raw`{\rtf1\ansi{\fonttbl{\f0\cpg850 D;}}\f0 ${dos}}`, "Résumé: Price 10ø"],
    ] as const) {
      const result = openRtf(bytes(source));
      if (result.type !== "document") throw new Error("Expected document");
      expect(result.pages[0]!.html).toBe(`<p data-rtf-whitespace>${text}</p>`);
    }
  });

  it("keeps a UTF-8 U+FEFF that starts a formatted run", () => {
    for (const source of [
      String.raw`{\rtf1\ansi\ansicpg65001 A{\b \'ef\'bb\'bfB}}`,
      String.raw`{\rtf1\ansi{\fonttbl{\f0\cpg65001 U;}}\f0 A{\b \'ef\'bb\'bfB}}`,
      String.raw`{\rtf1\ansi\ansicpg65001{\fonttbl{\f0\fcharset1 U;}}\f0 A{\b \'ef\'bb\'bfB}}`,
    ]) {
      const result = openRtf(bytes(source));
      if (result.type !== "document") throw new Error("Expected document");
      expect(result.pages[0]!.html).toBe("<p data-rtf-whitespace>A<strong>\uFEFFB</strong></p>");
    }
  });

  it("resolves RTF font and document code pages", () => {
    for (const [source, text] of [
      [String.raw`{\rtf1\ansi{\fonttbl{\f0\fcharset1 A;}}\ansicpg1251\f0 \'cf\'f0\'e8}`, "При"],
      [String.raw`{\rtf1\ansi{\fonttbl{\f0\fcharset204\fcharset1 A;}}\ansicpg1250\f0 \'e8}`, "č"],
      [String.raw`{\rtf1\ansi\ansicpg1251{\fonttbl{\f0\fcharset0 A;}}\f0 \'cf\'f0\'e8}`, "Ïðè"],
      [String.raw`{\rtf1\ansi{\fonttbl{\f0\cpg1251\fcharset1 A;}}\f0 \'df}`, "Я"],
      [String.raw`{\rtf1\ansi{\fonttbl{\f0\cpg1251 A;}{\f0\fcharset0 B;}}\f0 \'df}`, "ß"],
      [String.raw`{\rtf1\ansi\ansicpg28595 \'bf\'e0\'d8}`, "При"],
      [String.raw`{\rtf1\ansi{\fonttbl{\f0\cpg28592 I;}}\f0 \'e8}`, "č"],
    ] as const) {
      const result = openRtf(bytes(source));
      if (result.type !== "document") throw new Error("Expected document");
      expect(result.pages[0]!.html).toBe(`<p data-rtf-whitespace>${text}</p>`);
    }
  });

  it("reads saved notebook cells and preferred outputs without executing code", () => {
    const result = openNotebook(
      bytes(
        JSON.stringify({
          nbformat: 4,
          metadata: { language_info: { name: "python" } },
          cells: [
            { cell_type: "markdown", source: ["# Results"] },
            {
              cell_type: "code",
              source: ["print(42)"],
              outputs: [
                { output_type: "stream", text: ["\n  "] },
                { output_type: "display_data", data: {} },
                { data: { "text/html": [""] } },
                { data: { "text/html": [], "text/plain": "array fallback" } },
                { data: { "text/html": "", "text/plain": "\u001b[1mstring fallback\u001b[0m" } },
                { data: { "text/html": "  ", "text/plain": "space fallback" } },
                { output_type: "stream", text: ["\u001b[", "32m42\u001b[0m\n"] },
                {
                  output_type: "stream",
                  name: "stderr",
                  text: ["\r 10%|#         |", "\r100%|##########|\n", "done\r\n", "🚀 ready\rX\n"],
                },
                { data: { "text/html": ["<b>Results</b>"], "text/plain": ["Results"] } },
                {
                  data: {
                    "image/svg+xml": ['<svg xmlns="http://www.w3.org/2000/svg">', "<g/></svg>"],
                    "text/plain": "<graphviz.graphs.Digraph>",
                  },
                },
                {
                  data: {
                    "image/svg+xml": '<svg xmlns="http://www.w3.org/2000/svg"><g>',
                    "text/plain": "cut-off SVG label",
                  },
                },
                { output_type: "display_data", data: { "text/markdown": ["| a |\n", "|---|"] } },
                { data: { "text/plain": "plain wins", "text/markdown": "**markdown**" } },
                {
                  data: {
                    "text/plain": "<IPython.core.display.Markdown object>",
                    "text/markdown": "**saved markdown**",
                  },
                },
                {
                  data: {
                    "text/plain": "<IPython.core.display.Markdown object>",
                    "text/markdown": " ",
                  },
                },
                {
                  data: {
                    "text/plain": "<IPython.core.display.Markdown object>",
                    "text/markdown": "a".repeat(256_001),
                  },
                },
                { data: { "text/plain": "", "text/markdown": "**ready**" } },
                {
                  data: {
                    "text/plain":
                      "\u001b[0m\u001b[2K\u001b[?25l\u001b]0;title\u0007\u001b]0;title\u001b\\",
                    "text/markdown": "ANSI fallback",
                  },
                },
                { output_type: "stream", name: "stdout", text: "Status: 10%" },
                { output_type: "stream", name: "stdout", text: ["\r", "Status: Done\n"] },
                { output_type: "stream", name: "stderr", text: "\rDiagnostic" },
                { output_type: "stream", name: "stdout", text: "Keep this" },
                { output_type: "display_data", data: { "text/plain": "Saved result" } },
                { output_type: "stream", name: "stdout", text: "\rNext" },
                {
                  output_type: "display_data",
                  data: { "text/plain": "\u001b]0;Analysis\u0007Finished\u001b]2;x\u001b\\" },
                },
                { output_type: "stream", name: "stdout", text: "\u001b]0;Run\u0007Streamed" },
                {
                  output_type: "display_data",
                  data: { "text/plain": "\u009d0;C1\u009cEight-bit" },
                },
                {
                  output_type: "display_data",
                  data: { "text/plain": "\u001b]0;Analysis\u009cKept\u0007Done" },
                },
              ],
            },
          ],
        }),
      ),
    );
    expect(result).toEqual({
      type: "notebook",
      language: "python",
      cells: [
        { kind: "markdown", source: "# Results", outputs: [] },
        {
          kind: "code",
          source: "print(42)",
          outputs: [
            { kind: "text", text: "array fallback" },
            { kind: "text", text: "string fallback" },
            { kind: "text", text: "space fallback" },
            { kind: "text", text: "42\n" },
            { kind: "text", text: "100%|##########|\ndone\nX  ready\n" },
            { kind: "html", text: "<b>Results</b>" },
            {
              kind: "image",
              text: `data:image/svg+xml;charset=utf-8,${encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg"><g/></svg>')}`,
              fallback: "<graphviz.graphs.Digraph>",
            },
            { kind: "text", text: "cut-off SVG label" },
            { kind: "text", text: "| a |\n|---|" },
            { kind: "text", text: "plain wins" },
            { kind: "text", text: "**saved markdown**" },
            { kind: "text", text: "<IPython.core.display.Markdown object>" },
            { kind: "text", text: "<IPython.core.display.Markdown object>" },
            { kind: "text", text: "**ready**" },
            { kind: "text", text: "ANSI fallback" },
            { kind: "text", text: "Status: Done\n" },
            { kind: "text", text: "Diagnostic" },
            { kind: "text", text: "Keep this" },
            { kind: "text", text: "Saved result" },
            { kind: "text", text: "Next" },
            { kind: "text", text: "Finished" },
            { kind: "text", text: "Streamed" },
            { kind: "text", text: "Eight-bit" },
            { kind: "text", text: "Kept\u0007Done" },
          ],
        },
      ],
    });
    for (const name of ["", "Питон"]) {
      const blank = { nbformat: 4, metadata: { language_info: { name } }, cells: [] };
      expect(openNotebook(bytes(JSON.stringify(blank)))).toMatchObject({ language: "text" });
    }
    const kernelspec = { name: "python3", display_name: "Python 3", language: "python" };
    for (const [metadata, language] of [
      [{ kernelspec }, "python"],
      [{ language_info: { name: "" }, kernelspec }, "python"],
      [{ language_info: { name: "python" }, kernelspec: { language: "r" } }, "python"],
      [{ kernelspec: { name: "Python3" } }, "python"],
      [{ kernelspec: { name: "julia-1.11", display_name: "Julia 1.11" } }, "julia"],
      [{ kernelspec: { name: "Julia" } }, "julia"],
      [{ language_info: { name: "python" }, kernelspec: { name: "julia-1.11" } }, "python"],
      [{ kernelspec: { name: "juliaish-1.0" } }, "text"],
      [{ kernelspec: { name: { toString: null } } }, "text"],
      [{ language_info: { name: { toString: null } }, kernelspec: { language: "r" } }, "r"],
    ] as const) {
      expect(
        openNotebook(bytes(JSON.stringify({ nbformat: 4, metadata, cells: [] }))),
      ).toMatchObject({ language });
    }
    // IPython traceback frames can omit trailing newlines or place ANSI resets after them.
    const failed = openNotebook(
      bytes(
        JSON.stringify({
          nbformat: 4,
          cells: [
            {
              cell_type: "code",
              source: "fail()",
              outputs: [
                {
                  output_type: "error",
                  traceback: [
                    "-----",
                    "ValueError    Traceback (most recent call last)",
                    "Cell In[1], line 4\n----> 4 fail()\n",
                    "Cell In[1], line 2, in fail()\n----> 2     raise ValueError()\n",
                    "ValueError: preview proof",
                  ],
                },
                {
                  output_type: "error",
                  traceback: [
                    "Traceback (most recent call last):\n",
                    "  Cell In[2], line 5\n    fail()\n",
                    "ValueError: preview proof\n",
                  ],
                },
                {
                  output_type: "error",
                  traceback: [
                    "\u001b[31mTraceback (most recent call last):\n\u001b[0m",
                    "\u001b[38:2::255:0:0mCell In[3], line 1\n----> 1 fail()\n\u001b[0m\u001b[39m",
                    "\u001b[31mValueError: preview proof\n\u001b]0;title\u0007",
                    "final entry",
                  ],
                },
                {
                  output_type: "error",
                  ename: "ZeroDivisionError",
                  evalue: "division by zero",
                  traceback: [],
                },
                {
                  output_type: "error",
                  evalue: "\u001b]0;title\u0007\u001b[31mbad input\u001b[0m",
                  traceback: [],
                },
                {
                  output_type: "error",
                  ename: "RuntimeError",
                  evalue: "kernel reset",
                  traceback: ["\u001b[31m\u001b[0m", "  \n"],
                },
              ],
            },
          ],
        }),
      ),
    );
    if (failed.type !== "notebook") throw new Error("Expected notebook");
    expect(failed.cells[0]!.outputs).toEqual([
      {
        kind: "text",
        text: "-----\nValueError    Traceback (most recent call last)\nCell In[1], line 4\n----> 4 fail()\nCell In[1], line 2, in fail()\n----> 2     raise ValueError()\nValueError: preview proof",
      },
      {
        kind: "text",
        text: "Traceback (most recent call last):\n  Cell In[2], line 5\n    fail()\nValueError: preview proof\n",
      },
      {
        kind: "text",
        text: "Traceback (most recent call last):\nCell In[3], line 1\n----> 1 fail()\nValueError: preview proof\nfinal entry",
      },
      { kind: "text", text: "ZeroDivisionError: division by zero" },
      { kind: "text", text: "bad input" },
      { kind: "text", text: "RuntimeError: kernel reset" },
    ]);
    expect(() => openNotebook(bytes('{"nbformat":3,"cells":[]}'))).toThrow(
      expect.objectContaining({ code: "notebook-unsupported" }),
    );
    expect(() =>
      openNotebook(
        bytes(JSON.stringify({ nbformat: 4, cells: Array.from({ length: 501 }, () => ({})) })),
      ),
    ).toThrow(expect.objectContaining({ code: "notebook-unsupported" }));
  });

  it("bounds repeated OpenDocument spreadsheet cells and keeps sheet names and values", async () => {
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet><table:table table:name="Budget"><table:table-row table:number-rows-repeated="999999999"><table:table-cell table:number-columns-repeated="999999999"><text:p>Research<text:s text:c="0"/> &amp; design</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "ods");
    expect(result.type).toBe("ods");
    if (result.type !== "ods") throw new Error("Expected workbook");
    expect(result.sheets[0]!.name).toBe("Budget");
    expect(result.sheets[0]!.truncated).toBe(true);
    expect(result.sheets[0]!.rows).toHaveLength(500);
    expect(result.sheets[0]!.rows[0]).toHaveLength(50);
    expect(result.sheets[0]!.rows[0]![0]).toBe("Research & design");
    for (const invalid of ['table:number-columns-repeated="0"', 'text:c=""', 'text:c="-1"']) {
      const cell = invalid.startsWith("text:")
        ? `<table:table-cell><text:p>A<text:s ${invalid}/>B</text:p></table:table-cell>`
        : `<table:table-cell ${invalid}><text:p>A</text:p></table:table-cell>`;
      archive.file(
        "content.xml",
        `<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet><table:table table:name="Budget"><table:table-row>${cell}</table:table-row></table:table></office:spreadsheet></office:body></office:document-content>`,
      );
      await expect(openDocument(archive, "ods")).rejects.toMatchObject({
        code: "repeated-content-invalid",
      });
    }
  });

  it("keeps raised and lowered numbers in ODS cells", async () => {
    // LibreOffice Calc saves a raised or lowered character as a span with an automatic text style.
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties style:text-position="super 58%"/></style:style><style:style style:name="T2" style:family="text"><style:text-properties style:text-position="sub 58%"/></style:style></office:automatic-styles><office:body><office:spreadsheet><table:table table:name="Units"><table:table-row><table:table-cell office:value-type="string"><text:p>10 m<text:span text:style-name="T1">2</text:span></text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>H<text:span text:style-name="T2">2</text:span>O</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "ods");
    if (result.type !== "ods") throw new Error("Expected workbook");
    expect(result.sheets[0]!.rows[0]).toEqual(["10 m²", "H₂O"]);
  });

  it("keeps a raised or lowered ODS number whose span ends in a space", async () => {
    // LibreOffice Calc keeps a space formatted with the number inside the same span.
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties style:text-position="super 58%"/></style:style><style:style style:name="T2" style:family="text"><style:text-properties style:text-position="sub 58%"/></style:style></office:automatic-styles><office:body><office:spreadsheet><table:table table:name="Units"><table:table-row><table:table-cell office:value-type="string"><text:p>10<text:span text:style-name="T1">6 </text:span>requests, H<text:span text:style-name="T2">2 </text:span>gas</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "ods");
    if (result.type !== "ods") throw new Error("Expected workbook");
    expect(result.sheets[0]!.rows[0]).toEqual(["10⁶ requests, H₂ gas"]);
  });

  it("keeps raised and lowered ion charges in ODS cells", async () => {
    // LibreOffice Calc saves a raised charge such as the 2+ of Ca²⁺ as one span with a text style.
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties style:text-position="super 58%"/></style:style><style:style style:name="T2" style:family="text"><style:text-properties style:text-position="sub 58%"/></style:style><style:style style:name="rs3" style:family="text"><style:text-properties style:text-position="0% 100%"/></style:style></office:automatic-styles><office:body><office:spreadsheet><table:table table:name="Ions"><table:table-row><table:table-cell office:value-type="string"><text:p>Ca<text:span text:style-name="T1">2+</text:span></text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Na<text:span text:style-name="T1">+</text:span></text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>SO<text:span text:style-name="T2">4</text:span><text:span text:style-name="T1">2−</text:span></text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>a<text:span text:style-name="T1"><text:span text:style-name="rs3">+</text:span></text:span>b</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>x<text:span text:style-name="T1"><text:span text:style-name="T1">2</text:span><text:span text:style-name="rs3">+</text:span></text:span>y</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "ods");
    if (result.type !== "ods") throw new Error("Expected workbook");
    expect(result.sheets[0]!.rows[0]).toEqual(["Ca²⁺", "Na⁺", "SO₄²⁻", "a+b", "x²+y"]);
  });

  it("keeps ODS ruby readings apart from their cell text", async () => {
    const cells = [
      "<text:p><text:ruby><text:ruby-base>漢字</text:ruby-base><text:ruby-text>かんじ</text:ruby-text></text:ruby>の話</text:p>",
      "<text:p><text:ruby><text:ruby-base>東京</text:ruby-base><text:ruby-text> </text:ruby-text></text:ruby></text:p>",
    ].map((paragraph) => `<table:table-cell>${paragraph}</table:table-cell>`);
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet><table:table table:name="Words"><table:table-row>${cells.join("")}</table:table-row></table:table></office:spreadsheet></office:body></office:document-content>`,
    );
    const result = await openDocument(archive, "ods");
    if (result.type !== "ods") throw new Error("Expected workbook");
    expect(result.sheets[0]!.rows[0]).toEqual(["漢字(かんじ)の話", "東京"]);
  });

  // LibreOffice writes every index as the templates it was built from, then the built index.
  const indexes = [
    "table-of-content",
    "illustration-index",
    "table-index",
    "object-index",
    "user-index",
    "alphabetical-index",
    "bibliography",
  ].map(
    (name) =>
      `<text:${name}><text:${name}-source><text:index-title-template>Index</text:index-title-template><text:${name}-entry-template><text:index-entry-text/><text:index-entry-span>: </text:index-entry-span><text:index-entry-page-number/></text:${name}-entry-template></text:${name}-source><text:index-body><text:index-title><text:p>Index</text:p></text:index-title><text:p>Field notes: 1</text:p></text:index-body></text:${name}>`,
  );

  it("leaves out ODP objects on a layer hidden on screen", async () => {
    const ns =
      'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"';
    const frame = (layer: string, words: string) =>
      `<draw:frame draw:layer="${layer}"><draw:text-box><text:p>${words}</text:p></draw:text-box></draw:frame>`;
    const archive = new JSZip()
      .file(
        "styles.xml",
        `<office:document-styles ${ns}><office:styles/><office:master-styles><draw:layer-set><draw:layer draw:name="layout"/><draw:layer draw:name="Draft" draw:display="none"/><draw:layer draw:name="HandoutLayer" draw:display="printer"/></draw:layer-set></office:master-styles></office:document-styles>`,
      )
      .file(
        "content.xml",
        `<office:document-content ${ns}><office:body><office:presentation><draw:page draw:name="page1">${frame("layout", "Visible slide text")}${frame("Draft", "Draft note")}${frame("HandoutLayer", "Printed handout only")}</draw:page></office:presentation></office:body></office:document-content>`,
      );
    const result = await openDocument(archive, "odp");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages.map((page) => page.html)).toEqual(["<p>Visible slide text</p>"]);
  });

  it("shows each ODP slide's name for a slide name field", async () => {
    // Impress saves the field as the placeholder "<slide-name>" and an unnamed slide as "page2".
    const field = "<loext:page-name>&lt;slide-name&gt;</loext:page-name>";
    const page = (name: string) =>
      `<draw:page draw:name="${name}"><draw:frame><draw:text-box><text:p>Name ${field}</text:p></draw:text-box></draw:frame></draw:page>`;
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0"><office:body><office:presentation>${page("Intro")}${page("page2")}</office:presentation></office:body></office:document-content>`,
    );
    const result = await openDocument(archive, "odp");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages.map((page) => page.html)).toEqual([
      "<p>Name Intro</p>",
      "<p>Name Slide 2</p>",
    ]);
  });

  it("keeps counting ODP list numbers across adjacent lists until the shape or cell ends", async () => {
    // LibreOffice saves a numbered list from a PowerPoint deck as two lists; Impress shows 1, 2, 3.
    const numbered = (name: string) =>
      `<text:list-style style:name="${name}"><text:list-level-style-number text:level="1" style:num-suffix="." style:num-format="1"/></text:list-style>`;
    const list = (style: string, ...words: string[]) =>
      `<text:list text:style-name="${style}">${words.map((word) => `<text:list-item><text:p>${word}</text:p></text:list-item>`).join("")}</text:list>`;
    const cell = (content: string) => `<table:table-cell>${content}</table:table-cell>`;
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"><office:automatic-styles>${numbered("L2")}${numbered("L3")}${numbered("L7").replace('text:level="1"', 'text:level="1" text:start-value="7"')}</office:automatic-styles><office:body><office:presentation><draw:page draw:name="Plan"><draw:frame><draw:text-box>${list("L2", "First")}${list("L3", "Second", "Third")}<text:p>Note</text:p>${list("L3", "Fresh")}${list("L3", "Fresh too").replace("<text:list ", '<text:list text:continue-numbering="false" ')}${list("L7", "Seven")}</draw:text-box></draw:frame><draw:custom-shape>${list("L3", "Shape")}</draw:custom-shape><draw:frame><table:table><table:table-row>${cell(list("L2", "A"))}${cell(list("L3", "B"))}</table:table-row></table:table></draw:frame></draw:page></office:presentation></office:body></office:document-content>`,
    );
    const result = await openDocument(archive, "odp");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]?.html).toBe(
      '<ol><li><p>First</p></li></ol><ol start="2"><li><p>Second</p></li><li><p>Third</p></li></ol><p>Note</p><ol start="4"><li><p>Fresh</p></li></ol><ol><li><p>Fresh too</p></li></ol><ol start="7"><li><p>Seven</p></li></ol><ol><li><p>Shape</p></li></ol><table><tr><td><ol><li><p>A</p></li></ol></td><td><ol><li><p>B</p></li></ol></td></tr></table>',
    );
  });

  it("restarts ODP list numbers when the number format changes in a text box", async () => {
    // Impress shows 1. 2. then a) b) then 1. for these lists, not 1. 2. then c) d).
    const numbered = (name: string, format: string, suffix: string) =>
      `<text:list-style style:name="${name}"><text:list-level-style-number text:level="1" style:num-suffix="${suffix}" style:num-format="${format}"/></text:list-style>`;
    const list = (style: string, ...words: string[]) =>
      `<text:list text:style-name="${style}">${words.map((word) => `<text:list-item><text:p>${word}</text:p></text:list-item>`).join("")}</text:list>`;
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"><office:automatic-styles>${numbered("L2", "1", ".")}${numbered("L3", "a", ")")}${numbered("L4", "1", ".")}</office:automatic-styles><office:body><office:presentation><draw:page draw:name="Plan"><draw:frame><draw:text-box>${list("L2", "One", "Two")}${list("L3", "Alpha", "Beta")}${list("L4", "Three")}</draw:text-box></draw:frame></draw:page></office:presentation></office:body></office:document-content>`,
    );
    const result = await openDocument(archive, "odp");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]?.html).toBe(
      '<ol><li><p>One</p></li><li><p>Two</p></li></ol><ol type="a"><li data-odf-prefix="" data-odf-suffix=")" data-odf-format="a"><p>Alpha</p></li><li data-odf-prefix="" data-odf-suffix=")" data-odf-format="a"><p>Beta</p></li></ol><ol><li><p>Three</p></li></ol>',
    );
  });

  it.each(["odt"] as const)("reads %s text and rejects unsupported XML", async (kind) => {
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"><office:body>${kind === "odt" ? `<office:text><text:p>Field<text:s text:c="0"/> notes<text:note text:id="ftn1" text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body>\n  <text:p>Sourced on site</text:p></text:note-body></text:note> today<text:note text:id="edn1" text:note-class="endnote"><text:note-citation>i</text:note-citation><text:note-body><text:h>Appendix</text:h></text:note-body></text:note></text:p>${indexes.join("")}</office:text>` : '<draw:page draw:name="Overview"><text:h>Launch plan</text:h><presentation:notes><draw:frame><draw:text-box><text:p>Speaker only</text:p></draw:text-box></draw:frame></presentation:notes></draw:page>'}</office:body></office:document-content>`,
    );
    const result = await openDocument(archive, kind);
    expect(result.type).toBe("document");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toContain(kind === "odt" ? "Field notes" : "Launch plan");
    expect(result.pages[0]!.html).not.toContain("Speaker only");
    if (kind === "odt")
      expect(result.pages[0]!.html).toBe(
        `<p>Field notes<sup>1</sup> today<sup>i</sup></p>${"<p>Index</p><p>Field notes: 1</p>".repeat(indexes.length)}<hr><p><sup>1</sup>Sourced on site</p><p><sup>i</sup></p><h2>Appendix</h2>`,
      );
    for (const source of [
      '<!DOCTYPE x [<!ENTITY external SYSTEM "file:///etc/passwd">]><x>&external;</x>',
      '<html><body><p title="<!--">x</p><!DOCTYPE x [<!ENTITY e "boom">]><b title="-->">&e;</b></body></html>',
      '<html><body><p title="<![CDATA[">x</p><!DOCTYPE x [<!ENTITY e "boom">]><b title="]]>">&e;</b></body></html>',
      '<!DOC<!DOCTYPE a>TYPE x [<!EN<!DOCTYPE a>TITY e "boom">]><x>&e;</x>',
      '<?test <![CDATA[ ?><!DOCTYPE html [<!ENTITY e "boom">]><html><body><pre><![CDATA[x]]></pre></body></html>',
      '<?test <!-- ?><!DOCTYPE html [<!ENTITY e "boom">]><html><body><!-- x --></body></html>',
      "<html><body>" + "<!--".repeat(80_000) + "</body></html>",
      "<html><body>" + "<![CDATA[".repeat(80_000) + "</body></html>",
      '<html><body><p prototype="x">x</p></body></html>',
    ]) {
      archive.file("content.xml", source);
      await expect(openDocument(archive, kind)).rejects.toMatchObject({ code: "xml-invalid" });
    }
  });

  it("leaves Impress slide comments out of the ODP slide", async () => {
    // Impress saves a slide comment as officeooo:annotation and shows it only as a marker.
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:officeooo="http://openoffice.org/2009/office"><office:body><office:presentation><draw:page draw:name="page1"><draw:frame><draw:text-box><text:p>Slide text</text:p></draw:text-box></draw:frame><officeooo:annotation><dc:creator>Alice</dc:creator><dc:date>2026-12-01T10:00:00</dc:date><text:p>Fix this slide</text:p></officeooo:annotation></draw:page></office:presentation></office:body></office:document-content>`,
    );
    const result = await openDocument(archive, "odp");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe("<p>Slide text</p>");
  });

  it("keeps text formatting from the drawing style of an ODP shape", async () => {
    // Impress's Filled and Outlined drawing styles inherit bold text from its Shapes style.
    const ns =
      'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"';
    const archive = new JSZip()
      .file(
        "styles.xml",
        `<office:document-styles ${ns}><office:styles><style:style style:name="Graphic" style:family="graphic"/><style:style style:name="Shapes" style:family="graphic" style:parent-style-name="Graphic"><style:text-properties fo:font-size="18pt" fo:font-weight="bold"/></style:style><style:style style:name="Filled" style:family="graphic" style:parent-style-name="Shapes"><style:graphic-properties draw:fill="gradient"/></style:style><style:style style:name="Filled_20_Blue" style:display-name="Filled Blue" style:family="graphic" style:parent-style-name="Filled"><style:text-properties fo:color="#ffffff"/></style:style></office:styles></office:document-styles>`,
      )
      .file(
        "content.xml",
        `<office:document-content ${ns}><office:automatic-styles><style:style style:name="gr1" style:family="graphic" style:parent-style-name="Filled_20_Blue"><style:graphic-properties fo:min-height="0cm" fo:min-width="0cm"/><style:paragraph-properties style:writing-mode="lr-tb"/></style:style><style:style style:name="gr2" style:family="graphic"><style:text-properties style:text-underline-style="solid" style:text-line-through-style="solid" style:text-position="sub 58%"/></style:style><style:style style:name="P1" style:family="paragraph"><style:text-properties style:text-underline-style="none" style:text-line-through-style="none" style:text-position="0%"/></style:style></office:automatic-styles><office:body><office:presentation><draw:page draw:name="page1"><draw:custom-shape draw:style-name="gr1" draw:layer="layout"><text:p>Filled blue label</text:p><draw:enhanced-geometry draw:type="rectangle"/></draw:custom-shape><draw:custom-shape draw:style-name="gr2"><text:p>Old price</text:p><text:p text:style-name="P1">New price</text:p></draw:custom-shape></draw:page></office:presentation></office:body></office:document-content>`,
      );
    const result = await openDocument(archive, "odp");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<strong><p>Filled blue label</p></strong><p><sub><u><s>Old price</s></u></sub></p><p>New price</p>",
    );
  });

  it("keeps bold from the presentation style of an ODP title", async () => {
    // Impress's Sunset template makes titles bold in its title style, after the style's bullet list.
    const ns =
      'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"';
    const archive = new JSZip()
      .file(
        "styles.xml",
        `<office:document-styles ${ns}><office:styles><style:style style:name="Sunset-title" style:family="presentation"><style:graphic-properties draw:fill="none"><text:list-style style:name="Sunset-title"><text:list-level-style-bullet text:level="1" text:bullet-char="●"><style:text-properties fo:font-size="45%"/></text:list-level-style-bullet></text:list-style></style:graphic-properties><style:text-properties fo:font-size="33pt" fo:font-style="normal" fo:font-weight="bold"/></style:style></office:styles></office:document-styles>`,
      )
      .file(
        "content.xml",
        `<office:document-content ${ns}><office:automatic-styles><style:style style:name="pr1" style:family="presentation" style:parent-style-name="Sunset-title"><style:graphic-properties fo:min-height="2.5cm"/></style:style></office:automatic-styles><office:body><office:presentation><draw:page draw:name="page1"><draw:frame presentation:style-name="pr1" draw:layer="layout" presentation:class="title"><draw:text-box><text:p>Quarterly results</text:p></draw:text-box></draw:frame></draw:page></office:presentation></office:body></office:document-content>`,
      );
    const result = await openDocument(archive, "odp");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe("<strong><p>Quarterly results</p></strong>");
  });

  it("leaves the code of an ODT script field out of the preview", async () => {
    // Writer saves Insert > Field > Script with its code inline, and shows only a field mark, not the code.
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:script="urn:oasis:names:tc:opendocument:xmlns:script:1.0"><office:body><office:text><text:p>Total <text:script script:language="JavaScript">alert(1)</text:script>end.</text:p><text:p><text:script script:language="JavaScript">alert(2)</text:script></text:p><text:p>Below</text:p></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe("<p>Total end.</p><p><br></p><p>Below</p>");
  });

  it("keeps the prefix and suffix of ODT list numbers, as in 1) and (i)", async () => {
    // LibreOffice saves a Word list numbered "1)" or "(i)" with the brackets as the level's prefix and suffix.
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:automatic-styles><text:list-style style:name="L1"><text:list-level-style-number text:level="1" style:num-suffix=")" style:num-format="1"/></text:list-style><text:list-style style:name="L2"><text:list-level-style-number text:level="1" style:num-prefix="(" style:num-suffix=")" style:num-format="i"/></text:list-style><text:list-style style:name="L3"><text:list-level-style-number text:level="1" style:num-suffix="." style:num-format="a"/></text:list-style></office:automatic-styles><office:body><office:text><text:list text:style-name="L1"><text:list-item><text:p>One</text:p></text:list-item></text:list><text:list text:style-name="L2"><text:list-item><text:p>Two</text:p></text:list-item></text:list><text:list text:style-name="L3"><text:list-item><text:p>Three</text:p></text:list-item></text:list></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    // The browser's own markers always end in "."; a level that ends in "." keeps them.
    expect(result.pages[0]!.html).toBe(
      '<ol><li data-odf-prefix="" data-odf-suffix=")" data-odf-format="1"><p>One</p></li></ol><ol type="i"><li data-odf-prefix="(" data-odf-suffix=")" data-odf-format="i"><p>Two</p></li></ol><ol type="a"><li><p>Three</p></li></ol>',
    );
  });

  it("shows ODT characters in the Symbol font as the symbols, not private-use boxes", async () => {
    // Writer saves Symbol characters as U+F020 to U+F0FF; a style names the font directly or through
    // a font-face declaration, which can be called something other than the family.
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"><office:font-face-decls><style:font-face style:name="Symbol1" svg:font-family="Symbol" style:font-charset="x-symbol"/></office:font-face-decls><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties fo:font-family="Symbol" style:font-pitch="variable" style:font-charset="x-symbol"/></style:style><style:style style:name="T2" style:family="text"><style:text-properties style:font-name="Symbol1"/></style:style><style:style style:name="rs3" style:family="text"><style:text-properties style:font-name="Wingdings"/></style:style></office:automatic-styles><office:body><office:text><text:p text:style-name="Standard">Angle <text:span text:style-name="T1">\uf061</text:span> = 5<text:span text:style-name="T2">\uf0b1</text:span>2 <text:span text:style-name="T2"><text:span text:style-name="rs3">\uf061</text:span>\uf0ae</text:span> \uf061</text:p></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p>Angle <span>\u03b1</span> = 5<span>\u00b1</span>2 <span><span>\uf061</span>\u2192</span> \uf061</p>",
    );
  });

  it("keeps the blank lines of empty ODT paragraphs", async () => {
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties text:display="none"/></style:style></office:automatic-styles><office:body><office:text><text:p>Dear team,</text:p><text:p/><text:p><text:soft-page-break/></text:p><text:p><text:bookmark text:name="_GoBack"/></text:p><text:p><text:span text:style-name="T2"/></text:p><text:p><text:span text:style-name="T1">Draft</text:span></text:p><text:p>Thanks</text:p><text:h text:outline-level="1"/></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p>Dear team,</p><p><br></p><p><br></p><p><br></p><p><br></p><p></p><p>Thanks</p><h1><br></h1>",
    );
  });

  it("keeps the blank line after a line break that ends an ODT paragraph", async () => {
    // Writer lays out a paragraph ending in Shift+Enter with one more, empty line; a <br> that ends a block draws nothing.
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style></office:automatic-styles><office:body><office:text><text:p>Title<text:line-break/></text:p><text:p>Mid<text:line-break/>dle</text:p><text:p><text:span text:style-name="T1">Bold<text:line-break/></text:span></text:p><text:p><text:line-break/></text:p><text:p>A<draw:frame><draw:text-box><text:p>B<text:line-break/></text:p></draw:text-box></draw:frame></text:p></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p>Title<br><br></p><p>Mid<br>dle</p><p><span><strong>Bold<br></strong></span><br></p><p><br><br></p><p>A<p>B<br><br></p></p>",
    );
  });

  it("leaves ODT words without underline or strikethrough when their span turns them off", async () => {
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"><office:automatic-styles><style:style style:name="P1" style:family="paragraph" style:parent-style-name="Standard"><style:text-properties style:text-line-through-style="solid" style:text-line-through-type="single" style:text-underline-style="solid" style:text-underline-width="auto" style:text-underline-color="font-color"/></style:style><style:style style:name="T1" style:family="text"><style:text-properties style:text-line-through-style="none" style:text-line-through-type="none" style:text-underline-style="none"/></style:style></office:automatic-styles><office:body><office:text><text:p text:style-name="P1">Underlined <text:span text:style-name="T1">plain</text:span> end</text:p><text:p text:style-name="P1">Outer <text:span><text:span text:style-name="T1">nested</text:span></text:span></text:p><text:p text:style-name="P1">word<text:note text:id="ftn1" text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p>note</text:p></text:note-body></text:note></text:p></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    // Text decorations reach every descendant in CSS, so plain spans must sit outside <u> and <s> at any depth.
    expect(result.pages[0]!.html).toBe(
      "<p><u><s>Underlined </s></u><span>plain</span><u><s> end</s></u></p><p><u><s>Outer </s></u><span><span>nested</span></span></p><p><u><s>word</s></u><u><s><sup>1</sup></s></u></p><hr><p><sup>1</sup>note</p>",
    );
  });

  it("keeps ODT frame text out of the formatting of its paragraph, also through a link or its own span", async () => {
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink"><office:automatic-styles><style:style style:name="P2" style:family="paragraph"><style:text-properties fo:font-weight="bold"/></style:style><style:style style:name="T1" style:family="text"><style:text-properties fo:font-style="italic"/></style:style><style:style style:name="P1" style:family="paragraph" style:parent-style-name="Standard"><style:text-properties style:text-underline-style="solid" style:text-underline-width="auto" style:text-underline-color="font-color" fo:font-weight="bold"/></style:style><style:style style:name="fr1" style:family="graphic" style:parent-style-name="Frame"><style:graphic-properties style:vertical-pos="top" style:vertical-rel="paragraph-content" style:horizontal-pos="center" style:horizontal-rel="paragraph-content"/></style:style></office:automatic-styles><office:body><office:text><text:p text:style-name="P1"><draw:frame draw:style-name="fr1" draw:name="Frame1" text:anchor-type="paragraph" svg:width="1.9689in" draw:z-index="0"><draw:text-box fo:min-height="0in"><text:p text:style-name="Frame_20_contents">Inside frame</text:p></draw:text-box></draw:frame>Bold intro tail</text:p><text:p text:style-name="P2">Bold <text:a xlink:type="simple" xlink:href="https://example.com/">link <draw:frame draw:name="F1" text:anchor-type="as-char" svg:width="1in"><draw:text-box><text:p text:style-name="Frame_20_contents">In link</text:p></draw:text-box></draw:frame> more</text:a></text:p><text:p text:style-name="P2">Bold <text:span text:style-name="T1"><draw:frame draw:name="F2" text:anchor-type="as-char" svg:width="1in"><draw:text-box><text:p text:style-name="Frame_20_contents">In span</text:p></draw:text-box></draw:frame></text:span> end</text:p></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    // Inside <strong> or <u>, the browser would rebuild them around the frame's own paragraph.
    expect(result.pages[0]!.html).toBe(
      "<p><p>Inside frame</p><strong><u>Bold intro tail</u></strong></p><p><strong>Bold link </strong><p>In link</p><strong> more</strong></p><p><strong>Bold </strong><span><p>In span</p></span><strong> end</strong></p>",
    );
  });

  it("keeps ODT frame text out of the formatting of the span it sits in", async () => {
    // Writer saves a text box anchored as a character inside the span of the text around it.
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties fo:font-style="italic" fo:font-weight="bold"/></style:style><style:style style:name="fr1" style:family="graphic" style:parent-style-name="Frame"><style:graphic-properties style:vertical-pos="top" style:vertical-rel="baseline"/></style:style></office:automatic-styles><office:body><office:text><text:p text:style-name="Standard">Start <text:span text:style-name="T1">bold </text:span><text:span text:style-name="T1"><draw:frame draw:style-name="fr1" draw:name="Frame1" text:anchor-type="as-char" svg:width="2in" draw:z-index="0"><draw:text-box fo:min-height="0.3in"><text:p text:style-name="Standard">Inside frame</text:p></draw:text-box></draw:frame></text:span><text:span text:style-name="T1"><text:s/>after</text:span> end</text:p></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    // Inside <strong> or <em>, the browser would rebuild them around the frame's own paragraph.
    expect(result.pages[0]!.html).toBe(
      "<p>Start <span><strong><em>bold </em></strong></span><span><p>Inside frame</p></span><span><strong><em><span data-odf-whitespace> </span>after</em></strong></span> end</p>",
    );
  });

  it("continues ODT numbering past markerless nested lists", async () => {
    const ns =
      'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"';
    const style =
      '<text:list-style style:name="Numbered"><text:list-level-style-number text:level="1" text:start-value="2" style:num-format="1"/><text:list-level-style-number text:level="2" style:num-format="a"/></text:list-style>';
    const nested =
      "<text:list><text:list-item><text:p>Subitem</text:p></text:list-item></text:list>";
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content ${ns}><office:automatic-styles>${style}</office:automatic-styles><office:body><office:text>
        <text:list text:style-name="Numbered">
          <text:list-item>${nested}</text:list-item>
          <text:list-item><text:p>Three</text:p></text:list-item>
          <text:list-item>${nested}</text:list-item>
          <text:list-item><text:p>Four</text:p></text:list-item>
        </text:list>
        <text:list text:style-name="Numbered" text:continue-numbering="true" xml:id="second">
          <text:list-item text:start-value="19">${nested}</text:list-item>
          <text:list-item><text:p>Five</text:p></text:list-item>
        </text:list>
        <text:list text:style-name="Numbered" text:continue-list="second">
          <text:list-item><text:p>Six</text:p></text:list-item>
          <text:list-item text:start-value="7"><text:p>Seven</text:p>${nested}</text:list-item>
        </text:list>
      </office:text></office:body></office:document-content>`.replaceAll(/>\s+</g, "><"),
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    const sublist = '<ol type="a"><li><p>Subitem</p></li></ol>';
    expect(result.pages[0]!.html).toBe(
      `<ol start="3">${sublist}<li><p>Three</p></li>${sublist}<li><p>Four</p></li></ol>` +
        `<ol start="5">${sublist}<li><p>Five</p></li></ol>` +
        `<ol start="6"><li><p>Six</p></li><li value="7"><p>Seven</p>${sublist}</li></ol>`,
    );
  });

  it("hides markers on an ODT list level whose number format is empty, but not on its sub-levels", async () => {
    const ns =
      'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"';
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content ${ns}><office:automatic-styles>
        <text:list-style style:name="Steps">
          <text:list-level-style-number text:level="1" style:num-format=""/>
          <text:list-level-style-number text:level="2" style:num-format="a"/>
        </text:list-style>
      </office:automatic-styles><office:body><office:text>
        <text:list text:style-name="Steps"><text:list-item><text:p>Note</text:p>
          <text:list><text:list-item><text:p>Letter</text:p></text:list-item></text:list>
        </text:list-item></text:list>
      </office:text></office:body></office:document-content>`.replaceAll(/>\s+</g, "><"),
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      '<ul data-odf-unmarked><li><p>Note</p><ol type="a"><li><p>Letter</p></li></ol></li></ul>',
    );
  });

  it("keeps an ODP slide's indented bullets at their own levels", async () => {
    const ns =
      'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"';
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content ${ns}><office:body><office:presentation><draw:page draw:name="Slide"><draw:frame><draw:text-box>
        <text:list>
          <text:list-item><text:soft-page-break/><text:list>
            <text:list-item><text:p>Indented first</text:p></text:list-item>
            <text:list-item><text:list><text:list-item><text:p>Deep</text:p></text:list-item></text:list></text:list-item>
          </text:list></text:list-item>
          <text:list-item><text:p>Top</text:p></text:list-item>
        </text:list>
      </draw:text-box></draw:frame></draw:page></office:presentation></office:body></office:document-content>`.replaceAll(
        />\s+</g,
        "><",
      ),
    );
    const result = await openDocument(archive, "odp");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages.map((page) => page.html)).toEqual([
      "<ul><ul><li><p>Indented first</p></li><ul><li><p>Deep</p></li></ul></ul><li><p>Top</p></li></ul>",
    ]);
  });

  it("keeps ODT footnote citations inline on styled paragraphs", async () => {
    const archive = new JSZip().file(
      "content.xml",
      '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"><office:automatic-styles><style:style style:name="P1" style:family="paragraph"><style:text-properties fo:font-weight="normal" fo:font-style="normal"/></style:style></office:automatic-styles><office:body><office:text><text:p>Body<text:note text:id="ftn1" text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p text:style-name="P1">Note</text:p></text:note-body></text:note></text:p></office:text></office:body></office:document-content>',
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      "<p>Body<sup>1</sup></p><hr><p data-odf-normal-weight data-odf-normal-style><sup>1</sup>Note</p>",
    );
  });

  it("shows the checkboxes of an ODT task list, also on nested and individually ticked items", async () => {
    const ns =
      'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"';
    const archive = new JSZip().file(
      "content.xml",
      `<office:document-content ${ns}><office:automatic-styles>
        <text:list-style style:name="Tasks">
          <text:list-level-style-bullet text:level="1" text:bullet-char="☐"/>
          <text:list-level-style-bullet text:level="2" text:bullet-char="☒"/>
        </text:list-style>
        <text:list-style style:name="Done"><text:list-level-style-bullet text:level="1" text:bullet-char="☑"/></text:list-style>
        <text:list-style style:name="Plain"><text:list-level-style-bullet text:level="1" text:bullet-char="•"/></text:list-style>
      </office:automatic-styles><office:body><office:text>
        <text:list text:style-name="Tasks">
          <text:list-item><text:p>Open</text:p>
            <text:list><text:list-item><text:p>Dropped</text:p></text:list-item></text:list>
          </text:list-item>
          <text:list-item text:style-override="Done"><text:p>Ticked</text:p></text:list-item>
          <text:list-item text:style-override="Plain"><text:p>Bullet</text:p></text:list-item>
        </text:list>
      </office:text></office:body></office:document-content>`.replaceAll(/>\s+</g, "><"),
    );
    const result = await openDocument(archive, "odt");
    if (result.type !== "document") throw new Error("Expected document");
    expect(result.pages[0]!.html).toBe(
      '<ul><li data-odf-bullet="☐"><p>Open</p><ul><li data-odf-bullet="☒"><p>Dropped</p></li></ul></li>' +
        '<li data-odf-bullet="☑"><p>Ticked</p></li><li><p>Bullet</p></li></ul>',
    );
  });
});

describe("resolveEditorSelectedLineRange", () => {
  it("converts single, multi-line, trailing-column-0, backward, and multi selections", () => {
    expect(resolveEditorSelectedLineRange(undefined, 10)).toBeNull();
    expect(
      resolveEditorSelectedLineRange(
        [{ start: { line: 2, character: 4 }, end: { line: 2, character: 4 } }],
        10,
      ),
    ).toBeNull();
    expect(
      resolveEditorSelectedLineRange(
        [{ start: { line: 0, character: 2 }, end: { line: 0, character: 9 } }],
        10,
      ),
    ).toEqual({ startLine: 1, endLine: 1 });
    expect(
      resolveEditorSelectedLineRange(
        [{ start: { line: 1, character: 0 }, end: { line: 4, character: 0 } }],
        10,
      ),
    ).toEqual({ startLine: 2, endLine: 4 });
    expect(
      resolveEditorSelectedLineRange(
        [{ start: { line: 5, character: 3 }, end: { line: 2, character: 1 } }],
        10,
      ),
    ).toEqual({ startLine: 3, endLine: 6 });
    expect(
      resolveEditorSelectedLineRange(
        [
          { start: { line: 1, character: 0 }, end: { line: 2, character: 5 } },
          { start: { line: 6, character: 1 }, end: { line: 7, character: 0 } },
        ],
        10,
      ),
    ).toEqual({ startLine: 2, endLine: 7 });
  });
});

describe("unlockOpenDocument", () => {
  const fixture = NodeFS.readFileSync(
    new URL("../../../test/fixtures/file-passwords/locked.odt", import.meta.url),
  );

  it("unlocks the fixture identically with and without crypto.subtle, and rejects wrong passwords", async () => {
    const load = () => JSZip.loadAsync(fixture);
    const native = await load();
    await unlockOpenDocument(native, "open me");
    const expected = await native.file("content.xml")?.async("uint8array");
    expect(expected?.byteLength).toBeGreaterThan(0);

    vi.stubGlobal("crypto", undefined);
    try {
      const fallback = await load();
      await unlockOpenDocument(fallback, "open me");
      expect(await fallback.file("content.xml")?.async("uint8array")).toEqual(expected);
    } finally {
      vi.unstubAllGlobals();
    }

    await expect(unlockOpenDocument(await load(), "wrong")).rejects.toMatchObject({
      code: "password-incorrect",
    });
  });
});
