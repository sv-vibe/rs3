# rs3 icons

Each channel has an SVG source in its own directory. Install librsvg's
`rsvg-convert` on the build machine, then run `vp run icons:export` and
`vp run icons:check` from the repository root. The app uses the generated
files directly and needs no renderer at runtime.

The exporter creates the web, desktop and iOS renditions, including the
824 px macOS icon centered on a transparent 1024 px canvas. It copies
development icons into the web public directory. Release builds select
their channel through the existing web asset overrides.
