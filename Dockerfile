FROM rust:1.85-slim AS build
RUN apt-get update && apt-get install -y --no-install-recommends zip \
 && rustup target add wasm32-unknown-unknown

WORKDIR /plugin
COPY Cargo.toml ./
COPY src ./src
RUN cargo build --release --target wasm32-unknown-unknown

COPY manifest.json AGENTS.md ./
RUN cp target/wasm32-unknown-unknown/release/asaas.wasm plugin.wasm \
 && zip -j asaas.oxid manifest.json plugin.wasm AGENTS.md

FROM scratch
COPY --from=build /plugin/asaas.oxid /
