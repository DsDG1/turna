FROM mcr.microsoft.com/devcontainers/base:ubuntu-24.04

# System libraries needed by Flutter Linux desktop, Qt (PySide6), and Rust GUI.
RUN sudo apt-get update \
    && sudo apt-get install -y --no-install-recommends \
        ca-certificates curl git unzip xz-utils zip \
        clang cmake ninja-build pkg-config \
        libgtk-3-dev libglu1-mesa liblzma-dev libdbus-1-dev \
        libegl1 libgl1 libfontconfig1 libxkbcommon0 libxkbcommon-x11-0 \
        libxcb-cursor0 libxcb-xinerama0 libxkbcommon-dev \
        libgl1-mesa-dri libegl-mesa0 xvfb fonts-noto-cjk \
    && sudo rm -rf /var/lib/apt/lists/*

ENV FLUTTER_VERSION=3.44.5 \
    FLUTTER_ROOT=/opt/flutter
ENV PATH="${FLUTTER_ROOT}/bin:${FLUTTER_ROOT}/bin/cache/dart-sdk/bin:${PATH}"

# Flutter SDK pinned to the version used in CI.
RUN sudo git clone --depth 1 --branch "${FLUTTER_VERSION}" \
        https://github.com/flutter/flutter.git "${FLUTTER_ROOT}" \
    && sudo chown -R vscode:vscode "${FLUTTER_ROOT}" \
    && flutter config --no-analytics \
    && flutter precache --linux --web
