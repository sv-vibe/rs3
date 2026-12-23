# Building releases

There is no release pipeline. Build installers with the `dist:desktop:*` scripts in [Development](./00_development.md#desktop-artifacts) and install them over the old version.

## Invariants

- **Node pin:** `engines.node` in the root `package.json` must stay exact, because Node SEA builds reject mismatches. There is no macOS x64 CLI archive: SEA is unsupported there, so x64 desktop uses Electron.
- **Smoke fixture:** `scripts/fixtures/desktop-launch` is an old SQLite snapshot on purpose. It verifies forward migrations on packaged builds, so never regenerate it on schema changes.
- **Managed policy fixtures:** on each release, copy `apps/server/src/policy/fixtures/current.json` to `vX.Y.Z.json`. Never edit or delete keys in the frozen copies.

## Windows payload topology

Windows packages the bundled server and its unpacked native modules in `resources/server.asar` (+ `server.asar.unpacked`) and embeds the matching-architecture Linux CLI archive as `resources/wsl-runtime.tar.gz` + SHA-256 sidecar (passed via `--wsl-runtime`). Avoid whole-package smart unpacking (keeps unpacked file counts and NSIS differential blockmaps bounded). `scripts/build-desktop-artifact.ts` enforces all structural, native-load, and WSL archive checks at build time.

## Signing

- **macOS:** `CSC_LINK` (base64 `.p12`), `CSC_KEY_PASSWORD`, `APPLE_API_KEY` (raw `.p8`), `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` and `APPLE_TEAM_ID`.
- **Windows:** the `AZURE_TRUSTED_SIGNING_*` variables with `AZURE_TENANT_ID`, `AZURE_CLIENT_ID` and `AZURE_CLIENT_SECRET`.
