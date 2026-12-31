# Core Engine · market-intelligence-service (Rust)
# Contexto de build: raíz del repositorio.
FROM rust:1.94.1-bookworm@sha256:6ae102bdbf528294bc79ad6e1fae682f6f7c2a6e6621506ba959f9685b308a55 AS build
WORKDIR /repo

# El workspace virtual usa un único Cargo.lock; --locked exige todos los manifiestos.
COPY Cargo.toml Cargo.lock ./
COPY packages/idempotencia-http ./packages/idempotencia-http
COPY packages/api-scopes ./packages/api-scopes
COPY packages/analytics-service/Cargo.toml packages/analytics-service/Cargo.toml
COPY packages/api-gateway/Cargo.toml packages/api-gateway/Cargo.toml
COPY packages/commissions-service/Cargo.toml packages/commissions-service/Cargo.toml
COPY packages/field-service/Cargo.toml packages/field-service/Cargo.toml
COPY packages/finance-service/Cargo.toml packages/finance-service/Cargo.toml
COPY packages/identity-service/Cargo.toml packages/identity-service/Cargo.toml
COPY packages/inventory-service/Cargo.toml packages/inventory-service/Cargo.toml
COPY packages/item-service/Cargo.toml packages/item-service/Cargo.toml
COPY packages/logistics-service/Cargo.toml packages/logistics-service/Cargo.toml
COPY packages/market-intelligence-service/Cargo.toml packages/market-intelligence-service/Cargo.toml
COPY packages/notifications-service/Cargo.toml packages/notifications-service/Cargo.toml
COPY packages/orders-service/Cargo.toml packages/orders-service/Cargo.toml
COPY packages/pricing-service/Cargo.toml packages/pricing-service/Cargo.toml
COPY packages/storage-service/Cargo.toml packages/storage-service/Cargo.toml
COPY packages/stores-service/Cargo.toml packages/stores-service/Cargo.toml
COPY docs/openapi/market-intelligence-service ./docs/openapi/market-intelligence-service

# Cachea las dependencias del workspace con un binario vacío antes de copiar el código real.
RUN mkdir -p packages/market-intelligence-service/src \
    && echo "fn main() {}" > packages/market-intelligence-service/src/main.rs \
    && cargo build --release --locked -p market-intelligence-service

COPY packages/market-intelligence-service/src ./packages/market-intelligence-service/src
COPY packages/market-intelligence-service/tests ./packages/market-intelligence-service/tests
RUN touch packages/market-intelligence-service/src/main.rs \
    && cargo build --release --locked -p market-intelligence-service

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=build /repo/target/release/market-intelligence-service /usr/local/bin/market-intelligence-service
ENV NODE_ENV=production
EXPOSE 3009
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/market-intelligence-service"]
