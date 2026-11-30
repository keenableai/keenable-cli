# Keenable CLI in a container: `docker build -t keenable .`, then
#   docker run --rm keenable search "rust async runtime"
#   docker run --rm -e KEENABLE_API_KEY keenable fetch https://example.com
# The key comes from the environment (-e KEENABLE_API_KEY passes the host's
# value through without putting it on the command line). Nothing is published
# to a registry from this repository.

# Build stage: the release binary, from the locked dependencies.
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --bin keenable \
    && cp target/release/keenable /usr/local/bin/keenable

# Runtime stage: glibc, CA certificates and a non-root user, nothing else.
# The CLI also bundles the Mozilla roots, so TLS works without the OS store.
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /usr/local/bin/keenable /usr/local/bin/keenable
# Config, the stored key and the daemon socket live under $KEENABLE_HOME/.keenable
ENV KEENABLE_HOME=/home/nonroot
USER nonroot
ENTRYPOINT ["keenable"]
CMD ["--help"]
