# Hytale server image for the Hytale Auth extension: Java 25 plus an entrypoint that signs the
# server in with the token the extension passes. Published as ghcr.io/caloptreyx/hytale-auth by
# .github/workflows/image.yml. No game files or downloader are baked in: the entrypoint fetches
# both at start, so the image holds nothing that needs a Hytale account.
FROM        ghcr.io/caloptreyx/java:25

LABEL       org.opencontainers.image.source="https://github.com/Caloptreyx/Hytale-Auth"
LABEL       org.opencontainers.image.description="Hytale server runtime for the Hytale Auth extension"
LABEL       org.opencontainers.image.licenses=MIT

USER        root
RUN         apt-get update \
            && apt-get install -y --no-install-recommends jq \
            && rm -rf /var/lib/apt/lists/*
USER        container

COPY        --chmod=0755 ./entrypoint.sh /entrypoint.sh

# No tini: the entrypoint drops the account token from its environment and then execs the server,
# which runs as PID 1. Under tini, PID 1 would keep the container's first environment (token
# included) readable at /proc/1/environ for the server and its plugins.
ENTRYPOINT  ["/entrypoint.sh"]
