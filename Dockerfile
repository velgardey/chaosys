FROM rust:1.91-slim-bookworm AS dependencies
WORKDIR /src
COPY Cargo.* ./
COPY crates/core/Cargo.toml crates/core/
COPY crates/cli/Cargo.toml crates/cli/
COPY crates/agent/Cargo.toml crates/agent/
RUN mkdir crates/core/src crates/cli/src crates/agent/src && touch crates/agent/src/lib.rs crates/core/src/lib.rs crates/cli/src/main.rs
RUN --mount=type=secret,id=cargo_ca \
    if [ -f /run/secrets/cargo_ca ]; then export CARGO_HTTP_CAINFO=/run/secrets/cargo_ca; fi && \
    cargo fetch --locked
FROM dependencies AS build
COPY crates ./crates
RUN cargo build --frozen --release -p chaosys -p chaosys-agent

FROM debian:bookworm-slim
COPY --from=build /src/target/release/chaosys /usr/local/bin/
COPY --from=build /src/target/release/chaosys-agent /usr/local/bin/
WORKDIR /tmp
USER 10001:10001
ENTRYPOINT ["chaosys"]
CMD ["--help"]
