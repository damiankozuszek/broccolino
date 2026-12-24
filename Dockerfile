# Serwer Broccolino. Zwykłe instrukcje, bez dodatków BuildKit, żeby działał każdy Docker z Ubuntu.
FROM rust:1.100-slim-trixie AS build
WORKDIR /build
ENV CARGO_TARGET_DIR=/build/target
# Najpierw same zależności: ta warstwa zostaje w pamięci podręcznej między aktualizacjami.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src/bin && touch src/lib.rs \
 && echo 'fn main() {}' | tee src/bin/server.rs > src/bin/client.rs \
 && cargo build --release --locked --bins
COPY src src
ARG VERSION=
# Pliki z archiwum są starsze niż atrapy powyżej; bez `touch` cargo uznałby je za zbudowane.
RUN find src -name '*.rs' -exec touch {} + \
 && BROC_BUILD="$VERSION" cargo build --release --locked --bins

FROM debian:trixie-slim AS server
LABEL app=broccolino
COPY --from=build /build/target/release/broc-server /build/target/release/broc /usr/local/bin/
EXPOSE 7420
ENTRYPOINT ["broc-server"]
CMD ["--data", "/data"]

# Tylko na żądanie: deploy.ps1 -Test
FROM build AS test
COPY tests tests
COPY examples examples
CMD ["cargo", "test", "--release", "--locked"]
