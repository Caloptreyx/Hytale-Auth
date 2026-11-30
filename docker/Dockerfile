FROM --platform=$TARGETOS/$TARGETARCH eclipse-temurin:25-jdk

RUN apt-get update -y \
    && apt-get install -y curl libarchive-tools jq \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -d /home/container -m container

RUN curl -fsSL https://downloader.hytale.com/hytale-downloader.zip | bsdtar -xf- hytale-downloader-linux-amd64 \
    && chmod +x hytale-downloader-linux-amd64 \
    && mv hytale-downloader-linux-amd64 /usr/local/bin/hytale-downloader

RUN --mount=type=secret,id=access_token <<EOF
echo '{"access_token":"'$(cat /run/secrets/access_token)'","refresh_token":"","expires_at":2500000000,"branch":"release"}' > /tmp/.hytale-downloader-credentials.json
EOF

RUN hytale-downloader --credentials-path /tmp/.hytale-downloader-credentials.json --print-version > /hytale-release \
    && hytale-downloader --download-path /hytale-release.zip --credentials-path /tmp/.hytale-downloader-credentials.json \
    && rm -f /tmp/.hytale-downloader-credentials.json

USER container
ENV USER=container HOME=/home/container
WORKDIR /home/container

COPY --chmod=755 entrypoint.sh /entrypoint.sh

CMD [ "/bin/bash", "/entrypoint.sh" ]
