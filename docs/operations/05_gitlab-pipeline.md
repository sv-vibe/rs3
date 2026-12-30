# GitLab pipeline

`.gitlab-ci.yml` checks merge requests and the default branch, and any branch you start it for by hand or through the API. A version tag such as `v0.1.17.1` also builds both Windows apps and publishes the [native app](../user/install.md#native-app-windows-and-linux) as one zip.

## Use your own mirrors

[`.gitlab/mirrors.yaml`](../../.gitlab/mirrors.yaml) lists every image and every address the pipeline downloads from. It starts with the public ones. Either edit the lines, or set CI/CD variables of the same names on the GitLab project or group. A variable wins over the file, and one on a group applies to all its projects.

For Artifactory, create these repositories and fill in:

| Line              | Repository                                             | Value                                                     |
| ----------------- | ------------------------------------------------------ | --------------------------------------------------------- |
| `IMAGE_*`         | Docker, remote                                         | Full path with registry and tag, each from any registry   |
| `IMAGE_CI`        | Docker, local, or leave the project's own registry     | Full path without a tag. The pipeline pushes there        |
| `UBUNTU_URL`      | Debian, remote to `http://archive.ubuntu.com/ubuntu`   | `https://<host>/artifactory/<repository>`                 |
| `NPM_URL`         | npm, remote                                            | `https://<host>/artifactory/api/npm/<repository>`         |
| `CARGO_INDEX_URL` | Cargo, remote                                          | `https://<host>/artifactory/api/cargo/<repository>/index` |
| `NODE_URL`        | Generic, remote to `https://nodejs.org/dist`           | `https://<host>/artifactory/<repository>`                 |
| `RUST_URL`        | Generic, remote to `https://static.rust-lang.org/dist` | `https://<host>/artifactory/<repository>`                 |
| `GITHUB_URL`      | Generic, remote to `https://github.com`                | `https://<host>/artifactory/<repository>`                 |
| `WINDOWS_SDK_URL` | Generic, local                                         | Address of the archive [below](#windows-sdk)              |
| `PUBLISH_URL`     | Generic, local                                         | Folder for releases. Empty publishes nothing              |

The login for `PUBLISH_URL` needs the right to overwrite files. Without it, a release that broke off while uploading can't be repeated.

The `mirrors` job tries every address and names those that fail.

### Logins

Set these as CI/CD variables of the type **File**, except the last. Protect them if tags and branches that need them are protected.

| Variable             | Content                                                                                                 |
| -------------------- | ------------------------------------------------------------------------------------------------------- |
| `NETRC`              | A `.netrc` with a `machine` entry per host. Without it, `~/.netrc` in the job's container is used       |
| `CA_CERT`            | The company's CA certificate, if the mirrors need one                                                   |
| `DOCKER_AUTH_CONFIG` | A normal variable. GitLab pulls a job's image with it before any script runs, so `NETRC` cannot do that |

`.gitlab/setup.sh` turns them into `.npmrc`, Cargo's `config.toml` and `credentials.toml`, apt's sources and login, and Docker's `config.json`. It writes them only in the job's container, and the image build gets them as secrets, so they are never part of the image.

### Windows SDK

Without `WINDOWS_SDK_URL`, the image build takes Microsoft's headers and libraries from Microsoft. To mirror them, pack them once on a machine with internet access and upload the file. By using them you accept [Microsoft's license](https://go.microsoft.com/fwlink/?LinkId=2086102).

```sh
cargo install cargo-xwin --locked
XWIN_ARCH=x86_64 XWIN_CACHE_DIR=$PWD/sdk cargo xwin cache xwin
tar --zstd -cf windows-sdk.tar.zst -C sdk xwin
```

## Runner

- A Docker or Kubernetes executor on Linux x64.
- The `ci-image` job builds the CI image without Docker. Its container must be privileged, or run without the seccomp and AppArmor limits (`security_opt = ["seccomp=unconfined", "apparmor=unconfined"]` for the Docker executor). The other jobs need neither. The image is rebuilt only when `apps/native/packaging/Dockerfile`, `.gitlab/setup.sh` or an address changes.
- The runner's helper image is set in the runner's own configuration, not here.
- **Maximum artifacts size** in GitLab must allow about 500 MB. The default on your own GitLab is 100 MB, and then jobs on a tag fail while uploading.

## Release

Push a tag `v<version>`, with a [version of four numbers](./03_release.md#invariants), to a commit on the default branch. After all checks have passed, `publish` uploads to `$PUBLISH_URL/v<version>/`, with `SHA256SUMS` last. It never replaces a complete release; publish a new version instead.

The Electron app is built too, but not published. Its zip stays with the `electron` job for 30 days, and a failure there does not stop the release.

`install-test` installs the server from the zip on the oldest supported system, Debian 12, with the scripts the app runs over SSH.

## Move a pinned version

Every download has its version and checksum in `apps/native/packaging/Dockerfile`. Change both together, taking the checksum from the publisher. Node, pnpm and Electron must also match `package.json` and `apps/desktop/package.json`, and `ci_check_mirrors` in `.gitlab/setup.sh` names some of the versions.

A new GPUI version needs its shaders compiled again on Windows. The `programs` job stops and says how.
