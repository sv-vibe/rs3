# Building releases

The [GitLab pipeline](./05_gitlab-pipeline.md) releases the native app for Windows from version tags. Build everything else by hand: installers of the desktop app with the `dist:desktop:*` scripts in [Development](./00_development.md#desktop-artifacts), and the rest as below.

## Invariants

- **Versions:** rs3 releases have four numbers, such as `0.1.17.1`: the T3 Code release they contain, then rs3's own count. Raise the last number for each release, and start again at 1 after merging a newer T3 Code release. Three numbers always mean T3 Code itself. npm tools that insist on semver reject four numbers.
- **Node pin:** `engines.node` in the root `package.json` must stay exact, because Node SEA builds reject mismatches. There is no macOS x64 CLI archive: SEA is unsupported there, so x64 desktop uses Electron.
- **Smoke fixture:** `scripts/fixtures/desktop-launch` is an old SQLite snapshot on purpose. It verifies forward migrations on packaged builds, so never regenerate it on schema changes.
- **Managed policy fixtures:** on each release, copy `apps/server/src/policy/fixtures/current.json` to `v<version>.json`. Never edit or delete keys in the frozen copies.

## CLI archives

The archive bundles Node, the server and the web app, so the host needs none of them. Build each one on its own platform:

```sh
vp run --filter rs3 build
vp run build:resource-monitor
mkdir -p apps/server/dist/resource-monitor
cp native/resource-monitor/target/release/rs3-resource-monitor apps/server/dist/resource-monitor/
node apps/server/scripts/cli.ts build-exe
node scripts/build-cli-archive.ts --platform linux --arch x64 --version <version>
```

Archives go to `release-cli/`. Serve them with a `SHA256SUMS` file as described in [Install](../user/install.md#command-line).

## Native client

The packages of `apps/native` contain the client and a server archive. Build the Linux parts in the image of its Dockerfile, because a newer glibc would shut out older distributions. `<repo copy>` is a copy of this repository with its `node_modules`; the script writes build output into it.

```sh
docker build -t rs3-native-build -f apps/native/packaging/Dockerfile \
  --build-arg IMAGE_BASE="$(sed -n 's/^  IMAGE_BASE: "\(.*\)"$/\1/p' .gitlab/mirrors.yaml)" .

# In the image: server archives for Linux and Windows. The last argument adds OpenCode to the Linux one.
apps/native/packaging/build-server.sh <repo copy> <archives> <version> <linux monitor> <windows monitor> /opt/server-programs

# In the image: the client. Without RS3_VERSION it is a development build.
RS3_VERSION=<version> vp run build:native

# For Windows, also in the image
export RS3_VERSION=<version> GPUI_SHADERS_DIR=$PWD/apps/native/packaging/windows/shaders
cargo xwin build --locked --release --target x86_64-pc-windows-msvc --manifest-path apps/native/Cargo.toml -p rs3 -p rs3-webhost

# In the image: the packages
apps/native/packaging/linux/package.sh <version> <rs3> <server .tar.gz> <AppImage runtime> <out>
apps/native/packaging/windows/package.sh <version> <rs3.exe> <server .zip> <server .tar.gz> <out> [zip]
```

- The monitors are `rs3-resource-monitor` builds for each platform. `rs3-webhost` must lie beside `rs3`.
- The AppImage runtime is [`runtime-x86_64` of type2-runtime 20251108](https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64). `package.sh` refuses any other file.
- To move a pinned download (the base image, Node, pnpm, the runtime), change its version and its checksum together, taking the checksum from the publisher.
- `RS3_SIGN` names a command that signs the file it is given. Without it the packages are unsigned.
- The server archive must come from the same commit as the client.

## Windows payload topology

Windows packages the bundled server and its unpacked native modules in `resources/server.asar` (+ `server.asar.unpacked`) and embeds the matching-architecture Linux CLI archive as `resources/wsl-runtime.tar.gz` + SHA-256 sidecar (passed via `--wsl-runtime`). Avoid whole-package smart unpacking (keeps unpacked file counts bounded). `scripts/build-desktop-artifact.ts` enforces all structural, native-load, and WSL archive checks at build time.

## Signing

- **macOS:** `CSC_LINK` (base64 `.p12`), `CSC_KEY_PASSWORD`, `APPLE_API_KEY` (raw `.p8`), `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` and `APPLE_TEAM_ID`.
- **Windows:** the `AZURE_TRUSTED_SIGNING_*` variables with `AZURE_TENANT_ID`, `AZURE_CLIENT_ID` and `AZURE_CLIENT_SECRET`. `AZURE_TRUSTED_SIGNING_TIMESTAMP_RFC3161` has no default: signing stops without it. Microsoft's server is `http://timestamp.acs.microsoft.com`.
