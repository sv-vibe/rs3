# Native client

`apps/native` is a second desktop client, in Rust with GPUI, for Windows and Linux. It exists because
the Electron app costs far more memory. There is no macOS build. Build and check commands are in its
[README](../../apps/native/README.md).

## Relation to the web app

The web app is the specification. The native client looks and behaves like it, and differs only where
GPUI or the operating system forces it. Only the Machines panel has no web version, by decision. The
client does not run the web UI or `packages/client-runtime`.

The logic is a deliberate second copy in `apps/native/core`. Two things keep the copies together:

- `apps/native/wire` is generated from `packages/contracts`. A contract change needs
  `vp run native:generate` in the same change.
- `apps/native/conformance` runs the original TypeScript and the Rust port on the same input. After a
  change to ported logic, change the port and run the matching comparison. A port without a comparison
  drifts silently.

Text and behavior that the server can decide belong on the server, so they are not written twice.

## Processes

- The app starts and stops its own bundled server. It keeps its own data folder and keyring entries,
  so it never opens the Electron app's database.
- `rs3-webhost` is a separate process that shows web content: HTML, MCP apps, PDF and Office files.
  A web engine in the main process would cost the memory this client saves. PDF and Office files use
  the `viewer.html` page of `apps/web`, which holds no session and gets one signed file URL.
  On Linux WebKit's own sandbox is off by default, and wry has no switch for it. `rs3-webhost` turns
  it on by an environment variable, since a private page gets a context that wry makes itself. Where
  bubblewrap may not run, WebKit would end the program, so the page opens without it and says so.
  A page reaches only its own server and the origins an MCP app declared; the rest goes to a proxy that
  is not there. The page's own policy cannot do this, since the server that sends it is not trusted.
  WebView2 pages with other limits need another profile folder, or the second one does not open.
- `paste/` stands in for the unmaintained `paste` crate with its maintained fork. Drop it once no
  dependency asks for `paste`.
- The scripts for SSH and WSL are exported from `packages/ssh` and `apps/desktop` with
  `packaging/export-scripts.mjs`. Run it again when those change; never edit the exported copies.

## Traps

- GPUI's SVG renderer opens every file or network path a drawing names. Pass each drawing the app did
  not make itself through `svg::without_files` first.
- `cx.open_url` hands any address to the system, which also starts programs and opens network paths.
  Use `links::open` for addresses from a server or a forge, and `Live::open_link` for those in an
  environment's output: `localhost` there is that computer, so it needs a forwarded port.
  Both ask before they leave for a site the user does not trust. Only addresses this app made itself,
  or that the user has just approved, may skip that.
- Other users of the machine can read command lines, so nothing secret goes into an address that is
  opened in the browser.
- GPUI's `truncate` stops wrapping but keeps line breaks, unlike CSS `nowrap`. Put text that may have
  several lines, such as a command, on one line before it goes into a row of fixed height.
- GPUI drops the state of rows that leave the screen, so the timeline keeps its text selection as data.
- On Windows a press on a drag area goes to the system unless the element above occludes it. Every
  control in a top bar must occlude.
- Bring a window to the front with `desktop::raise`. GPUI's `activate_window` fakes a press of Alt on
  Windows, which shows the menu bar.
- On Linux the window's shadow is part of the window. Lay out with `titlebar::room`, not
  `viewport_size`.
- To see whether a port is free, bind without listening (`host::claim`). Listening on every address
  makes Windows ask the user about the firewall.
- Escape stops the agent. Every new overlay must be added to the `yields` of that command.
- A bundled static font must not keep its `STAT` table, or Windows files it under another family name.
