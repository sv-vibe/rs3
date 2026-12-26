# Runs the pipeline in .gitlab-ci.yml, and builds the app and both server archives against an old
# glibc, so they run on the distributions the packages name. Ubuntu, because build-cli-archive.ts
# copies its libatomic. Every download is pinned: whoever changes one of them would otherwise be
# part of each release. The addresses come from .gitlab/mirrors.yaml, and logins never reach a layer.
ARG IMAGE_BASE
FROM ${IMAGE_BASE}
SHELL ["/bin/bash", "-eo", "pipefail", "-c"]
ARG UBUNTU_URL NPM_URL CARGO_INDEX_URL NODE_URL RUST_URL GITHUB_URL WINDOWS_SDK_URL
ENV CI_MIRRORS_FILE=/opt/ci/mirrors.yaml
COPY .gitlab/setup.sh .gitlab/mirrors.yaml /opt/ci/

RUN --mount=type=secret,id=netrc --mount=type=secret,id=ca --mount=type=tmpfs,target=/run/home \
  export HOME=/run/home NETRC=/run/secrets/netrc CA_BUNDLE=/run/secrets/ca; . /opt/ci/setup.sh \
  && export APT_CONFIG=$HOME/.config/rs3-ci/apt.conf DEBIAN_FRONTEND=noninteractive \
  && apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl libcurl4-openssl-dev libexpat1-dev zlib1g-dev libpcre2-dev git xz-utils zstd zip unzip patchelf python3 file procps openssh-client pkg-config build-essential libatomic1 \
    libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libx11-xcb-dev libfontconfig1-dev libfreetype-dev \
    libssl-dev libasound2-dev libvulkan-dev libgtk-3-dev libwebkit2gtk-4.1-dev libclang-dev clang llvm cmake squashfs-tools fakeroot nsis osslsigncode \
  && rm -rf /var/lib/apt/lists/* && ci_check_mirrors

ARG NODE=26.15.1
ARG NODE_SHA256=382e7f8a496c242fcfa2063d23d7904cb5b0629a6cb059e26548f047511e41ae
# The Windows server is built around this file. The build would fetch it from nodejs.org itself.
ARG NODE_EXE_SHA256=b1ace379282a421fdd144e7b4b6870bec23daba268f8919e3405b307d7c5500e
# The program itself, because the `pnpm` package would fetch it unchecked.
ARG PNPM=12.26.0
ARG PNPM_SHA256=672f6842cc67f2141b1d452f456d8dcb262d091e4671afaa3c612667806e54ce
# The build for processors without AVX2, which virtual machines often hide.
ARG OPENCODE=2.6.7
ARG OPENCODE_SHA256=c25f16a0ccd911d9f84ebb672b6dfb6504479d0458e3238c27840624c17af2a8
RUN --mount=type=secret,id=netrc --mount=type=secret,id=ca --mount=type=tmpfs,target=/run/home \
  export HOME=/run/home NETRC=/run/secrets/netrc CA_BUNDLE=/run/secrets/ca; . /opt/ci/setup.sh; cd /run/home \
  && ci_fetch NODE_URL /v$NODE/node-v$NODE-linux-x64.tar.xz $NODE_SHA256 node.tar.xz \
  && tar -xJf node.tar.xz -C /usr/local --strip-components=1 --no-same-owner \
  && ci_fetch NODE_URL /v$NODE/win-x64/node.exe $NODE_EXE_SHA256 /root/.cache/tsdown/node/v$NODE/win-x64/node.exe \
  && ci_fetch NPM_URL /@pnpm/exe.linux-x64/-/exe.linux-x64-$PNPM.tgz $PNPM_SHA256 pnpm.tgz \
  && tar -xzf pnpm.tgz -C /usr/local/bin --strip-components=1 --no-same-owner package/pnpm && chmod 755 /usr/local/bin/pnpm \
  && ci_fetch NPM_URL /@opencode/cli-linux-x64-baseline/-/cli-linux-x64-baseline-$OPENCODE.tgz $OPENCODE_SHA256 opencode.tgz \
  && mkdir -p /opt/server-programs && tar -xzf opencode.tgz -C /opt/server-programs --strip-components=2 --no-same-owner package/bin/opencode \
  && chmod 755 /opt/server-programs/opencode

# The oldest Git that has everything rs3 uses, and the tests check. Ubuntu's own is older.
ARG GIT=2.42.4
ARG GIT_SHA256=1b58a11dcf6388af2fc72fa87f751a59977515140fc3652c678432800bae22ba
RUN --mount=type=secret,id=netrc --mount=type=secret,id=ca --mount=type=tmpfs,target=/run/home \
  export HOME=/run/home NETRC=/run/secrets/netrc CA_BUNDLE=/run/secrets/ca; . /opt/ci/setup.sh; cd /run/home \
  && ci_fetch GITHUB_URL /git/git/archive/refs/tags/v$GIT.tar.gz $GIT_SHA256 git.tar.gz && tar -xzf git.tar.gz \
  && make -s -j"$(nproc)" -C git-$GIT prefix=/usr/local USE_LIBPCRE=1 NO_TCLTK=1 NO_GETTEXT=1 NO_PERL=1 NO_PYTHON=1 INSTALL_SYMLINKS=1 install

# For the test job: some tests take away a permission, which root would not notice.
RUN useradd --create-home ci

# Rust's own linker for Windows programs: Ubuntu's is too old for libghostty-vt.
ARG RUST=1.100.1
ARG RUST_SHA256=cf0d1dc00dbccc0bc63ec0bdb3da8bafe3e969cb3fbfa36dc5e6205467a50fea
ARG RUST_WINDOWS_SHA256=d0c5ef973943cc926f5d57716ffbaec82f94f30557da4607a668ba9b09b922a6
RUN --mount=type=secret,id=netrc --mount=type=secret,id=ca --mount=type=tmpfs,target=/run/home \
  export HOME=/run/home NETRC=/run/secrets/netrc CA_BUNDLE=/run/secrets/ca; . /opt/ci/setup.sh; cd /run/home \
  && ci_fetch RUST_URL /rust-$RUST-x86_64-unknown-linux-gnu.tar.xz $RUST_SHA256 rust.tar.xz \
  && ci_fetch RUST_URL /rust-std-$RUST-x86_64-pc-windows-msvc.tar.xz $RUST_WINDOWS_SHA256 rust-windows.tar.xz \
  && tar -xJf rust.tar.xz && tar -xJf rust-windows.tar.xz \
  && rust-$RUST-x86_64-unknown-linux-gnu/install.sh --prefix=/usr/local --disable-ldconfig --components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu \
  && rust-std-$RUST-x86_64-pc-windows-msvc/install.sh --prefix=/usr/local --disable-ldconfig \
  && ln -s /usr/local/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld /usr/local/bin/lld-link

# Microsoft's headers and libraries, which cargo-xwin gives to the compiler.
ARG CARGO_XWIN=0.25.0
ENV XWIN_CACHE_DIR=/opt/xwin XWIN_ARCH=x86_64 XWIN_ACCEPT_LICENSE=1 XWIN_HTTP_RETRIES=5
RUN --mount=type=secret,id=netrc --mount=type=secret,id=ca --mount=type=tmpfs,target=/run/home \
  export HOME=/run/home NETRC=/run/secrets/netrc CA_BUNDLE=/run/secrets/ca; . /opt/ci/setup.sh; cd /run/home \
  && cargo install cargo-xwin --version $CARGO_XWIN --locked --root /usr/local \
  && if [ -n "$WINDOWS_SDK_URL" ]; then \
    mkdir -p /opt/xwin && curl --netrc-optional -fsSL --connect-timeout 30 --speed-limit 1 --speed-time 120 --retry 5 "$WINDOWS_SDK_URL" | tar --zstd -x -C /opt/xwin --no-same-owner; \
  else for try in 1 2 3; do cargo xwin cache xwin && break; done; fi \
  && test -f /opt/xwin/xwin/DONE

# Put where Electron's and electron-builder's own downloaders look first.
ARG ELECTRON=44.13.3
ARG ELECTRON_SHA256=a0d99f3d753967b721265ecdd6d53ce57877604add9e63e345559a22e5d28bf2
ARG ELECTRON_WINDOWS_SHA256=0f3c0bc3c1b41eece303c88aa87755c7368b3394cba0d643079a45b4d5b23ced
ARG WIN_CODE_SIGN_SHA256=cdaec7154dda7cc31f88d886e2489379a0625a737d610b5ae7f62a12f16743a4
ARG SEVEN_ZIP_SHA256=d151bb44b2a9d9bfc52813ce4cac042916394a0ab8a56bd5d221a5dc9ef8d5d7
RUN --mount=type=secret,id=netrc --mount=type=secret,id=ca --mount=type=tmpfs,target=/run/home \
  export HOME=/run/home NETRC=/run/secrets/netrc CA_BUNDLE=/run/secrets/ca; . /opt/ci/setup.sh \
  && at=/electron/electron/releases/download/v$ELECTRON \
  && cache=/root/.cache/electron/$(printf %s "https://github.com$at" | sha256sum | cut -d' ' -f1) \
  && ci_fetch GITHUB_URL $at/electron-v$ELECTRON-linux-x64.zip $ELECTRON_SHA256 $cache/electron-v$ELECTRON-linux-x64.zip \
  && ci_fetch GITHUB_URL $at/electron-v$ELECTRON-win32-x64.zip $ELECTRON_WINDOWS_SHA256 $cache/electron-v$ELECTRON-win32-x64.zip \
  && printf '%s *%s\n' $ELECTRON_SHA256 electron-v$ELECTRON-linux-x64.zip $ELECTRON_WINDOWS_SHA256 electron-v$ELECTRON-win32-x64.zip \
    >/root/.cache/electron/SHASUMS256.txt-$ELECTRON \
  && at=/electron-userland/electron-builder-binaries/releases/download cache=/root/.cache/electron-builder \
  && ci_fetch GITHUB_URL $at/winCodeSign-2.6.0/winCodeSign-2.6.0.7z $WIN_CODE_SIGN_SHA256 $cache/winCodeSign-2.6.0/winCodeSign-2.6.0.7z \
  && ci_fetch GITHUB_URL $at/7zip@1.0.0/7zip-linux-x64.tar.gz $SEVEN_ZIP_SHA256 $cache/7zip@1.0.0/7zip-linux-x64.tar.gz
