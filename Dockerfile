# The Broccolino server
FROM rust:1.100-slim-trixie AS build
WORKDIR /build
ENV CARGO_TARGET_DIR=/build/target
# The dependencies alone first: this layer stays in the cache between updates.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src/bin && touch src/lib.rs \
 && echo 'fn main() {}' | tee src/bin/server.rs src/bin/tray.rs > src/bin/client.rs \
 && cargo build --release --locked --no-default-features --bins
COPY src src
ARG VERSION=
# The real files are older than the stand-ins above; without `touch` cargo would take them for built.
RUN find src -name '*.rs' -exec touch {} + \
 && BROC_BUILD="$VERSION" cargo build --release --locked --no-default-features --bins

FROM debian:trixie-slim AS server
LABEL org.opencontainers.image.source=https://github.com/damiankozuszek/broccolino
COPY --from=build /build/target/release/broc-server /build/target/release/broc /usr/local/bin/
EXPOSE 7420 7421
VOLUME /data
HEALTHCHECK --interval=5s --timeout=5s --start-period=120s CMD ["broc-server", "--check"]
ENTRYPOINT ["broc-server", "--data", "/data", "--web", "0.0.0.0:7421"]
