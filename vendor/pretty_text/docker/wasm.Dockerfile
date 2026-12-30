FROM rust:1.100.1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85
ARG TARGETARCH
RUN set -eux; \
    case "$TARGETARCH" in \
      arm64) platform=aarch64-linux; sum=1646cc35fb7c740c466595608588ee82e98b09f46b3976c6c79340c942df5bda; about_sum=eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e ;; \
      amd64) platform=x86_64-linux; sum=cd8f0476b2cf39b5ea938b1617cfd26b288323049ba623db111b49da718fd4a1; about_sum=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4 ;; \
      *) echo "unsupported architecture $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/wasm-tools.tar.gz "https://github.com/bytecodealliance/wasm-tools/releases/download/v1.264.0/wasm-tools-1.264.0-$platform.tar.gz"; \
    echo "$sum  /tmp/wasm-tools.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/wasm-tools.tar.gz -C /usr/local/bin --strip-components=1 --wildcards '*/wasm-tools'; \
    about="cargo-about-0.9.3-${platform%-linux}-unknown-linux-musl"; \
    curl -fsSL -o /tmp/cargo-about.tar.gz "https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.3/$about.tar.gz"; \
    echo "$about_sum  /tmp/cargo-about.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/cargo-about.tar.gz -C /usr/local/bin --strip-components=1 "$about/cargo-about"; \
    rm /tmp/*.tar.gz; \
    rustup target add wasm32-unknown-unknown
