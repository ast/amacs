# syntax=docker/dockerfile:1
ARG RUST_VERSION=1.90
FROM rust:${RUST_VERSION}-slim AS build
WORKDIR /src
ENV CARGO_HOME="/cargo" \
    LANG=C.UTF-8
COPY --from=deps /cargo /cargo
RUN --mount=type=cache,target=/src/target \
    if [ -n "$CI" ]; then echo "in CI"; fi && \
    cargo build --release

FROM debian:bookworm-slim@sha256:0123abcd
LABEL org.opencontainers.image.title="amacs"
EXPOSE 8080/tcp
USER nobody
ENTRYPOINT ["/usr/bin/amacs", "--daemon"]
