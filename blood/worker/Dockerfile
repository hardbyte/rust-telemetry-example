# The worker for the jobs of the book app in Blood. Its context is the root of the repository, as it
# uses `bookapp-dal`.
ARG RUST_VERSION=1.100

FROM rust:${RUST_VERSION}-trixie AS build
WORKDIR /src
ENV SQLX_OFFLINE=true
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --package ingestion-worker && \
    cp target/release/ingestion-worker /ingestion-worker

FROM debian:trixie-slim
COPY --from=build /ingestion-worker /usr/local/bin/
CMD ["ingestion-worker"]
