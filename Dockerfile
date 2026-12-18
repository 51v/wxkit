# syntax=docker/dockerfile:1
FROM debian:trixie-slim

ARG WXKIT_VERSION=0.10.1

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && curl -fsSL "https://github.com/liusheng22/wxkit/releases/download/v${WXKIT_VERSION}/wxkit-x86_64-unknown-linux-gnu.tar.gz" \
       | tar -xz -C /usr/local/bin wxkit \
    && chmod +x /usr/local/bin/wxkit \
    && wxkit --version

ENTRYPOINT ["wxkit", "mcp"]
