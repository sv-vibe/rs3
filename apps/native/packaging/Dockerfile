# Builds the Linux app and both server archives against an old glibc, so they run on the
# distributions the packages name. Ubuntu, because build-cli-archive.ts copies its libatomic.
FROM ubuntu:22.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    ca-certificates curl git xz-utils zip unzip patchelf python3 file pkg-config build-essential libatomic1 \
    libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libx11-xcb-dev libfontconfig1-dev libfreetype-dev \
    libssl-dev libasound2-dev libvulkan-dev libgtk-3-dev libwebkit2gtk-4.1-dev libclang-dev clang cmake squashfs-tools fakeroot nsis osslsigncode \
  && rm -rf /var/lib/apt/lists/*
ARG NODE=26.15.1
RUN curl -fsSL https://nodejs.org/dist/v${NODE}/node-v${NODE}-linux-x64.tar.xz | tar -xJ -C /usr/local --strip-components=1
RUN npm install -g pnpm@12.26.0
