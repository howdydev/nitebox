# Build from the repository root:
#   docker build -f crates/sync-server/Dockerfile .
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY crates/sync-server/ .
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* && useradd -r -u 10001 nitebox
COPY --from=build /src/target/release/nitebox-sync /usr/local/bin/nitebox-sync
USER nitebox
ENV PORT=8080
EXPOSE 8080
CMD ["nitebox-sync"]
