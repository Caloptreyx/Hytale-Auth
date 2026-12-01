#!/bin/bash
# Hytale server entrypoint for the Hytale Auth extension.
#
# The extension adds HYTALE_TOKEN (an access token of the Hytale account linked in the panel) and
# HYTALE_PROFILE (that account's game profile UUID) to every server whose egg has the `hytale`
# feature. Before the server starts, this script uses them for two things and then drops them:
#   1. installing or updating the server: the token resolves the patchline's current build at
#      account-data.hytale.com (the endpoint the Hytale downloader uses), and the zip is fetched
#      from the presigned link it returns and checked against the build's SHA-256;
#   2. a game session from sessions.hytale.com, passed to the server as
#      HYTALE_SERVER_SESSION_TOKEN and HYTALE_SERVER_IDENTITY_TOKEN, so it boots signed in.
# Without a token (no account linked), or when that download fails, the official Hytale downloader
# installs the server instead; it asks for its own login in the console once. The server then
# starts signed out.
#
# Environment:
#   STARTUP          startup command from the panel; {{VAR}} is replaced with ${VAR} (required)
#   RUN_DOWNLOADER   1 (default) installs or updates the server on start, 0 skips it
#   BRANCH           patchline: release (default) or pre-release
#   AUTO_AUTH        1 (default) signs the server in with the linked account, 0 leaves it to /auth
#   HYTALE_TOKEN     set by the extension: access token of the linked account
#   HYTALE_PROFILE   set by the extension: game profile UUID to sign in as
#
# The token never reaches the server. curl reads it from stdin, not from its command line; it is
# unset before the server replaces this shell (exec); and the image runs this script as PID 1
# without tini, so no process keeps the environment the container started with. The session and
# identity tokens stay, since HytaleServer.jar reads them from its environment.

cd /home/container || exit 1

export TZ="${TZ:-UTC}"
INTERNAL_IP=$(ip route get 1 2>/dev/null | awk '{print $(NF-2); exit}')
export INTERNAL_IP

PATCHLINE="${BRANCH:-release}"
DOWNLOADER=./hytale-downloader/hytale-downloader-linux
DOWNLOADER_URL=https://downloader.hytale.com/hytale-downloader.zip
GAME_ASSETS_URL=https://account-data.hytale.com/game-assets
NEW_SESSION_URL=https://sessions.hytale.com/game-session/new

log() {
    echo "[hytale-auth] $*"
}

# curl with the account token as a header read from stdin; the rest of the arguments are curl's.
with_token() {
    printf 'Authorization: Bearer %s\n' "${HYTALE_TOKEN}" | curl -fsS --retry 2 --max-time 30 -H @- "$@"
}

installed_version() {
    cat .hytale-version 2>/dev/null || cat hytale-version 2>/dev/null
}

# Unzips .hytale-server.zip over the server and records its version ($1).
install_zip() {
    if unzip -q -o .hytale-server.zip -d .; then
        echo "$1" > .hytale-version
        rm -f hytale-version
        log "Installed server $1 (${PATCHLINE})."
    else
        log "Could not extract the server download."
    fi
    rm -f .hytale-server.zip
}

# Installs or updates the server with the linked account. Fails (for the downloader to take over)
# when Hytale does not answer as expected.
update_with_account() {
    local link manifest version path sha256
    link=$(with_token "${GAME_ASSETS_URL}/version/${PATCHLINE}.json" | jq -r '.url // empty' 2>/dev/null)
    [[ "${link}" == https://* ]] && manifest=$(curl -fsS --retry 2 --max-time 30 "${link}")
    version=$(jq -r '.version // empty' <<< "${manifest}" 2>/dev/null)
    path=$(jq -r '.download_url // empty' <<< "${manifest}" 2>/dev/null)
    sha256=$(jq -r '.sha256 // empty | ascii_downcase' <<< "${manifest}" 2>/dev/null)
    if [[ ! "${version}" =~ ^[A-Za-z0-9._+-]{1,128}$ || ! "${path}" =~ ^[A-Za-z0-9_+-][A-Za-z0-9._+-]*(/[A-Za-z0-9_+-][A-Za-z0-9._+-]*)*$ \
        || ! "${sha256}" =~ ^[0-9a-f]{64}$ ]]; then
        log "Could not look up the current ${PATCHLINE} build with the linked account."
        return 1
    fi

    if [[ -f Server/HytaleServer.jar && "$(installed_version)" == "${version}" ]]; then
        log "Server ${version} (${PATCHLINE}) is up to date."
        return 0
    fi

    log "Downloading server ${version} (${PATCHLINE}) with the Hytale account linked in the panel."
    link=$(with_token "${GAME_ASSETS_URL}/${path}" | jq -r '.url // empty' 2>/dev/null)
    if [[ "${link}" != https://* ]] || ! curl -fsSL --retry 3 -o .hytale-server.zip "${link}"; then
        log "Server download failed."
    elif ! echo "${sha256}  .hytale-server.zip" | sha256sum -c --status; then
        log "Server download failed: checksum mismatch."
    else
        install_zip "${version}"
        return 0
    fi
    rm -f .hytale-server.zip
    return 1
}

# Servers from an egg whose installer does not fetch the downloader get it on their first start.
ensure_downloader() {
    [[ -x "${DOWNLOADER}" ]] && return 0
    log "Fetching the Hytale downloader."
    mkdir -p hytale-downloader
    if curl -fsSL --retry 3 -o hytale-downloader/downloader.zip "${DOWNLOADER_URL}" \
        && unzip -q -o hytale-downloader/downloader.zip hytale-downloader-linux-amd64 -d hytale-downloader; then
        mv -f hytale-downloader/hytale-downloader-linux-amd64 "${DOWNLOADER}"
        chmod +x "${DOWNLOADER}"
    fi
    rm -f hytale-downloader/downloader.zip
    [[ -x "${DOWNLOADER}" ]]
}

# Installs or updates the server with the Hytale downloader and its own login, kept in the server
# directory.
update_with_downloader() {
    local available installed args=(-skip-update-check -patchline "${PATCHLINE}")
    if ! ensure_downloader; then
        log "Could not fetch the Hytale downloader."
        return
    fi
    [[ -f Server/HytaleServer.jar ]] || log "Downloading the server with the Hytale downloader. Log in with the code below if asked."
    # tee: the downloader's login prompt must reach the console, not only the captured version.
    available=$("${DOWNLOADER}" "${args[@]}" -print-version 2>&1 | tee /dev/stderr | tail -n 1)
    installed=$(installed_version)
    if [[ -f Server/HytaleServer.jar && -n "${installed}" && "${available}" == "${installed}" ]]; then
        log "Server ${installed} (${PATCHLINE}) is up to date."
    elif "${DOWNLOADER}" "${args[@]}" -download-path .hytale-server.zip; then
        install_zip "${available}"
    else
        log "Server download failed."
        rm -f .hytale-server.zip
    fi
}

start_session() {
    local response session identity
    response=$(with_token -X POST "${NEW_SESSION_URL}" -H "Content-Type: application/json" \
        --data "$(jq -cn --arg uuid "${HYTALE_PROFILE}" '{uuid: $uuid}')")
    session=$(jq -r '.sessionToken // empty' <<< "${response}" 2>/dev/null)
    identity=$(jq -r '.identityToken // empty' <<< "${response}" 2>/dev/null)

    if [[ -n "${session}" && -n "${identity}" ]]; then
        export HYTALE_SERVER_SESSION_TOKEN="${session}"
        export HYTALE_SERVER_IDENTITY_TOKEN="${identity}"
        log "Signed in with the Hytale account linked in the panel."
    else
        log "Could not start a game session with the linked account; the server starts signed out (/auth login device)."
    fi
}

if [[ ! "${PATCHLINE}" =~ ^[a-z0-9-]{1,32}$ ]]; then
    log "Unknown patchline '${PATCHLINE}'."
    exit 1
fi

if [[ "${RUN_DOWNLOADER:-1}" == "1" ]]; then
    if [[ -z "${HYTALE_TOKEN}" ]] || ! update_with_account; then
        update_with_downloader
    fi
fi

if [[ "${AUTO_AUTH:-1}" == "1" ]]; then
    if [[ -n "${HYTALE_TOKEN}" && -n "${HYTALE_PROFILE}" ]]; then
        start_session
    else
        log "No Hytale account is linked in the panel; the server starts signed out."
    fi
fi

unset HYTALE_TOKEN HYTALE_PROFILE

if [[ ! -f Server/HytaleServer.jar || ! -f Assets.zip ]]; then
    log "Server/HytaleServer.jar or Assets.zip is missing: the server is not installed. Check the log above and restart."
    exit 1
fi

java -version

MODIFIED_STARTUP=$(printf '%s' "${STARTUP}" | sed -e 's/{{/${/g' -e 's/}}/}/g')
echo ":/home/container$ ${MODIFIED_STARTUP}"

eval "exec ${MODIFIED_STARTUP}"
