FROM rust:1-slim-bookworm AS build
ARG TARGETARCH
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && \
    install -D target/release/tui-seanyang-ca "/out/${TARGETARCH}/tui-seanyang-ca"

FROM debian:bookworm-slim
ARG TARGETARCH
LABEL org.opencontainers.image.source=https://github.com/aicheye/tui.seanyang.ca

# The host key in existing volumes belongs to user 999.
RUN useradd --system --uid 999 --shell /usr/sbin/nologin appuser && \
    install -d -o appuser -g appuser /data

# release.yml replaces the build stage with binaries it has already built.
COPY --from=build /out/${TARGETARCH}/tui-seanyang-ca /usr/local/bin/

ENV SSH_PORT=2222 \
    SSH_HOST_KEY=/data/host_key \
    RUST_LOG=info
EXPOSE 2222
VOLUME ["/data"]
USER appuser
HEALTHCHECK --interval=30s --timeout=3s --start-period=20s --start-interval=1s \
    CMD ["bash", "-c", "</dev/tcp/127.0.0.1/2222"]
ENTRYPOINT ["tui-seanyang-ca"]
