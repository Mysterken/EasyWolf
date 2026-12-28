# EasyWolf container images, from one multi-stage file.
#
# The default (last) stage is the PACKAGER: it packages a game for the web, Linux or Android
# without Rust or Python on the host. It is published as ghcr.io/mysterken/easywolf/easywolf-pack.
#
#   docker run --rm -v "$(pwd)":/game ghcr.io/mysterken/easywolf/easywolf-pack --target web --output dist/
#   docker run --rm -v "$(pwd)":/game ghcr.io/mysterken/easywolf/easywolf-pack --target linux
#   docker run --rm -v "$(pwd)":/game -v easywolf-cache:/cache \
#       ghcr.io/mysterken/easywolf/easywolf-pack --target android
#
# /game is the folder that holds the game's Data/ (or Data.wolf); --output is relative to it. The
# entry point is tools/docker_pack.py, which runs tools/package_desktop.py,
# crates/wolf-web/build.sh or `wolf-desktop --pack`. Windows and macOS packages are not made here
# (see its docstring).
# web and linux compile the engine inside the container (the Rust libraries come from crates.io),
# so the first run takes a while. android compiles nothing: it downloads easywolf-android.apk of
# the EasyWolf release of the image's version, once per /cache.
#
# The published image holds no Android SDK or NDK. tools/check_image.py checks that the stages it
# is built from never reach the ones that do, and looks through the layers of the built image.
#
#   docker build -t easywolf-pack .
#
# The `dev` stage is the hermetic build and test environment (the desktop, wasm32 and Android
# toolchains, `just` and `cargo-apk`), so the quality gates run the same on any host. It holds
# Google's Android SDK and NDK under their licences: build it for yourself, do not publish it.
#
#   docker build --target dev -t easywolf-dev .
#   docker run --rm easywolf-dev                      # just check (the image holds a copy of the tree)
#   docker run --rm -v "$PWD":/workspace easywolf-dev just test
#   docker run --rm -v "$PWD":/workspace easywolf-dev just apk sample
#
# The reference games (.targets/) are not in the image (.dockerignore); mount them with the tree
# to run the explorer, the audits and the goldens. Tests that need them skip when they are absent.

# ---------------------------------------------------------------------------
# base: system packages and the Rust toolchain with every target
# ---------------------------------------------------------------------------
FROM ubuntu:24.04 AS base

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        curl \
        git \
        libasound2-dev \
        libfontconfig1-dev \
        libudev-dev \
        libxkbcommon-x11-dev \
        pkg-config \
        python3 \
        unzip \
        zip \
    && rm -rf /var/lib/apt/lists/*

# The version in rust-toolchain.toml (tools/lint_toolchain.py compares them).
ARG RUST_VERSION=1.101.0

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --no-modify-path --profile minimal \
        --default-toolchain "${RUST_VERSION}" \
        --component rustfmt --component clippy \
        --target x86_64-unknown-linux-gnu \
        --target wasm32-unknown-unknown \
        --target aarch64-linux-android

# ---------------------------------------------------------------------------
# tools: `just` and `cargo-apk`, built once and copied into the final image
# ---------------------------------------------------------------------------
FROM base AS tools

# The versions the project is developed and released with
# (.github/workflows/release.yml pins cargo-apk the same way).
ARG JUST_VERSION=1.59.0
ARG CARGO_APK_VERSION=0.10.0

RUN cargo install --locked --root /opt/tools just --version "${JUST_VERSION}" \
    && cargo install --locked --root /opt/tools cargo-apk --version "${CARGO_APK_VERSION}"

# ---------------------------------------------------------------------------
# jdk: what the Android builds of `android` and `dev` need on top of `base`
# ---------------------------------------------------------------------------
FROM base AS jdk

RUN apt-get update \
    && apt-get install -y --no-install-recommends openjdk-21-jdk \
    && rm -rf /var/lib/apt/lists/*

# ---------------------------------------------------------------------------
# android: the SDK platform, build tools and NDK cargo-apk builds against
# ---------------------------------------------------------------------------
FROM jdk AS android

ARG CMDLINE_TOOLS_BUILD=11076708
ARG ANDROID_PLATFORM=android-34
ARG ANDROID_BUILD_TOOLS=34.0.0
ARG ANDROID_NDK_VERSION=28.2.13676358

ENV ANDROID_HOME=/opt/android

RUN mkdir -p "${ANDROID_HOME}/cmdline-tools" \
    && curl -fsSL -o /tmp/cmdline-tools.zip \
        "https://dl.google.com/android/repository/commandlinetools-linux-${CMDLINE_TOOLS_BUILD}_latest.zip" \
    && unzip -q /tmp/cmdline-tools.zip -d /tmp/cmdline-tools \
    && mv /tmp/cmdline-tools/cmdline-tools "${ANDROID_HOME}/cmdline-tools/latest" \
    && rm -rf /tmp/cmdline-tools /tmp/cmdline-tools.zip

RUN yes | "${ANDROID_HOME}/cmdline-tools/latest/bin/sdkmanager" --licenses > /dev/null \
    && "${ANDROID_HOME}/cmdline-tools/latest/bin/sdkmanager" \
        "platform-tools" \
        "platforms;${ANDROID_PLATFORM}" \
        "build-tools;${ANDROID_BUILD_TOOLS}" \
        "ndk;${ANDROID_NDK_VERSION}"

# ---------------------------------------------------------------------------
# dev: the toolchain, the tools, the SDK and the source tree
# ---------------------------------------------------------------------------
FROM jdk AS dev

ARG ANDROID_NDK_VERSION=28.2.13676358

ENV ANDROID_HOME=/opt/android \
    ANDROID_SDK_ROOT=/opt/android \
    ANDROID_NDK_ROOT=/opt/android/ndk/${ANDROID_NDK_VERSION} \
    ANDROID_NDK_HOME=/opt/android/ndk/${ANDROID_NDK_VERSION} \
    NDK_HOME=/opt/android/ndk/${ANDROID_NDK_VERSION} \
    # oboe's C++ runtime is linked statically, so the APK needs no
    # libc++_shared.so (the same flags as tools/package_apk.py and CI).
    CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-lc++_static -C link-arg=-lc++abi"

COPY --from=tools /opt/tools/bin/just /opt/tools/bin/cargo-apk /usr/local/cargo/bin/
COPY --from=android /opt/android /opt/android

# A tree mounted from the host belongs to another user.
RUN git config --system --add safe.directory '*'

WORKDIR /workspace
COPY . .

CMD ["just", "check"]

# ---------------------------------------------------------------------------
# bindgen: the wasm-bindgen CLI at the version of the crate in Cargo.lock (a prebuilt, checksummed
# release, as in .github/workflows/deploy-pages.yml)
# ---------------------------------------------------------------------------
FROM base AS bindgen

COPY Cargo.lock /tmp/Cargo.lock
RUN version=$(grep -A1 '^name = "wasm-bindgen"$' /tmp/Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p') \
    && wb="wasm-bindgen-${version}-x86_64-unknown-linux-musl" \
    && base="https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${version}" \
    && cd /tmp \
    && curl -fsSL --retry 5 -O "$base/$wb.tar.gz" -O "$base/$wb.tar.gz.sha256sum" \
    && echo "$(cut -d' ' -f1 "$wb.tar.gz.sha256sum")  $wb.tar.gz" | sha256sum -c - \
    && tar -xzf "$wb.tar.gz" \
    && install -D "$wb/wasm-bindgen" /opt/bindgen/bin/wasm-bindgen

# ---------------------------------------------------------------------------
# desktop: wolf-desktop of this tree, which puts a game into the released Android app
# ---------------------------------------------------------------------------
FROM base AS desktop

WORKDIR /workspace
COPY . .
RUN cargo build --release --locked -p wolf-desktop \
    && install -D target/release/wolf-desktop /opt/desktop/wolf-desktop

# ---------------------------------------------------------------------------
# pack (default): the packager. The source tree, the Rust toolchain, wasm-bindgen, wolf-desktop
# and the entry point. Nothing here may come from `jdk`, `android` or `dev`.
# ---------------------------------------------------------------------------
FROM base AS pack

COPY --from=bindgen /opt/bindgen/bin/wasm-bindgen /usr/local/cargo/bin/
COPY --from=desktop /opt/desktop/wolf-desktop /usr/local/bin/

# Where the downloaded Android app is kept; mount a volume here to keep it.
ENV XDG_CACHE_HOME=/cache

# A tree mounted from the host belongs to another user.
RUN git config --system --add safe.directory '*'

WORKDIR /workspace
COPY . .

# The game is mounted at /game.
ENTRYPOINT ["python3", "/workspace/tools/docker_pack.py"]
CMD ["--help"]
