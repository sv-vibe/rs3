# Builds the Linux app and both server archives against an old glibc, so they run on the
# distributions the packages name. Ubuntu, because build-cli-archive.ts copies its libatomic.
# Every download is pinned: whoever changes one of them would otherwise be part of each release.
FROM ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    ca-certificates curl git xz-utils zip unzip patchelf python3 file pkg-config build-essential libatomic1 \
    libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libx11-xcb-dev libfontconfig1-dev libfreetype-dev \
    libssl-dev libasound2-dev libvulkan-dev libgtk-3-dev libwebkit2gtk-4.1-dev libclang-dev clang cmake squashfs-tools fakeroot nsis osslsigncode \
  && rm -rf /var/lib/apt/lists/*
ARG NODE=26.15.1
ARG NODE_SHA256=382e7f8a496c242fcfa2063d23d7904cb5b0629a6cb059e26548f047511e41ae
RUN curl -fsSL https://nodejs.org/dist/v${NODE}/node-v${NODE}-linux-x64.tar.xz -o /tmp/node.tar.xz \
  && echo "${NODE_SHA256}  /tmp/node.tar.xz" | sha256sum -c - \
  && tar -xJf /tmp/node.tar.xz -C /usr/local --strip-components=1 && rm /tmp/node.tar.xz
# The program itself, because the `pnpm` package would fetch it unchecked.
ARG PNPM=12.26.0
ARG PNPM_SHA256=672f6842cc67f2141b1d452f456d8dcb262d091e4671afaa3c612667806e54ce
RUN curl -fsSL https://registry.npmjs.org/@pnpm/exe.linux-x64/-/exe.linux-x64-${PNPM}.tgz -o /tmp/pnpm.tgz \
  && echo "${PNPM_SHA256}  /tmp/pnpm.tgz" | sha256sum -c - \
  && tar -xzf /tmp/pnpm.tgz -C /usr/local/bin --strip-components=1 package/pnpm && chmod 755 /usr/local/bin/pnpm && rm /tmp/pnpm.tgz
