#!/bin/bash
# Hytale server entrypoint for the Hytale Auth extension.
#
# The extension adds HYTALE_TOKEN (an access token of the Hytale account linked in the panel) and
# HYTALE_PROFILE (that account's game profile UUID) to every server whose egg has the `hytale`
# feature. Before the server starts, this script uses them for two things and then drops them:
#   1. the Hytale downloader, which installs or updates the server without a console login;
#   2. a game session from sessions.hytale.com, passed to the server as
#      HYTALE_SERVER_SESSION_TOKEN and HYTALE_SERVER_IDENTITY_TOKEN, so it boots signed in.
# Without a token (no account linked) the downloader asks for its own login in the console once,
# and the server starts signed out.
#
# Environment:
#   STARTUP          startup command from the panel; {{VAR}} is replaced with ${VAR} (required)
#   RUN_DOWNLOADER   1 (default) installs or updates the server on start, 0 skips it
#   BRANCH           patchline: release (default) or pre-release
#   AUTO_AUTH        1 (default) signs the server in with the linked account, 0 leaves it to /auth
#   HYTALE_TOKEN     set by the extension: access token of the linked account
#   HYTALE_PROFILE   set by the extension: game profile UUID to sign in as
#
# The token never reaches the server: it is unset before the server replaces this shell (exec),
# and the image runs this script as PID 1 without tini, so no process keeps the environment the
# container started with. The session and identity tokens stay, since HytaleServer.jar reads them
# from its environment.

cd /home/container || exit 1

export TZ="${TZ:-UTC}"
INTERNAL_IP=$(ip route get 1 2>/dev/null | awk '{print $(NF-2); exit}')
export INTERNAL_IP

PATCHLINE="${BRANCH:-release}"
DOWNLOADER=./hytale-downloader/hytale-downloader-linux
DOWNLOADER_URL=https://downloader.hytale.com/hytale-downloader.zip

log() {
    echo "[hytale-auth] $*"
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

update_server() {
    local credentials="" args available installed
    args=(-skip-update-check -patchline "${PATCHLINE}")

    # With a linked account the downloader gets the panel's token through a private, short-lived
    # credentials file; without one it uses (and on first use asks for) its own login, kept in the
    # server directory.
    if [[ -n "${HYTALE_TOKEN}" ]]; then
        credentials=$(mktemp)
        jq -cn --arg patchline "${PATCHLINE}" --argjson expires "$(($(date +%s) + 3600))" \
            '{access_token: env.HYTALE_TOKEN, refresh_token: "", expires_at: $expires, branch: $patchline}' > "${credentials}"
        args+=(-credentials-path "${credentials}")
    fi

    # tee: a login prompt from the downloader must reach the console, not only the captured version.
    available=$("${DOWNLOADER}" "${args[@]}" -print-version 2>&1 | tee /dev/stderr | tail -n 1)
    installed=$(cat .hytale-version 2>/dev/null || cat hytale-version 2>/dev/null)

    if [[ -f Server/HytaleServer.jar && -n "${installed}" && "${available}" == "${installed}" ]]; then
        log "Server ${installed} (${PATCHLINE}) is up to date."
    elif "${DOWNLOADER}" "${args[@]}" -download-path .hytale-server.zip; then
        if unzip -q -o .hytale-server.zip -d .; then
            echo "${available}" > .hytale-version
            rm -f hytale-version
            log "Installed server ${available} (${PATCHLINE})."
        else
            log "Could not extract the server download."
        fi
    else
        log "Server download failed."
    fi

    rm -f .hytale-server.zip
    [[ -n "${credentials}" ]] && rm -f "${credentials}"
}

start_session() {
    local response session identity
    # The token goes to curl on stdin, not on its command line.
    response=$(printf 'Authorization: Bearer %s\n' "${HYTALE_TOKEN}" \
        | curl -fsS --retry 2 -X POST https://sessions.hytale.com/game-session/new \
            -H @- -H "Content-Type: application/json" \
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

if [[ "${RUN_DOWNLOADER:-1}" == "1" ]]; then
    if ensure_downloader; then
        update_server
    else
        log "Could not fetch the Hytale downloader."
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
