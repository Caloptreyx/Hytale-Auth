# Hytale Auth

A minimal [Calagopus Panel](https://calagopus.com) extension:
link your Hytale account once in Admin settings, automatically rotate OAuth tokens every 30 minutes,
and inject `HYTALE_TOKEN` and `HYTALE_PROFILE` into servers whose egg includes the `hytale` feature.

Package name: `dev.caloptreyx.hytaleauth` · Requires panel `>=1.2.10`

## Setup

1. Install the `dev_caloptreyx_hytaleauth.c7s.zip` extension in your Calagopus panel (`panel-rs extensions add` and `panel-rs extensions apply`).
2. Import the included egg (`egg/egg-hytale.yml` or `egg/hytale-egg.json`) into a nest.
3. Open **Admin → Extensions → Hytale Auth**.
4. Click **Link Hytale account**, authorize the connection in the Hytale tab, then return to the panel page and wait for the fields to populate automatically.
5. Create Hytale servers using the imported egg. Tokens rotate automatically every 30 minutes, and you can manually edit `Hytale Access Token`, `Hytale Refresh Token`, or `Hytale Profile UUID` at any time.

## How it works & security

- Access and refresh tokens are stored encrypted in Calagopus's settings store (`APP_ENCRYPTION_KEY`) and are never logged.
- A background task (`hytale-auth-refresh`) runs on the primary panel instance every 30 minutes to exchange the refresh token for a fresh access and refresh token pair.
- When Wings fetches configuration for a server whose egg includes the `hytale` feature, the extension injects `HYTALE_TOKEN` and `HYTALE_PROFILE` into the container environment.
- In `docker/entrypoint.sh`, the initial `bash` process runs the downloader (if enabled) and requests `HYTALE_SERVER_SESSION_TOKEN` / `HYTALE_SERVER_IDENTITY_TOKEN` from `https://sessions.hytale.com/game-session/new`, then calls `unset HYTALE_TOKEN HYTALE_PROFILE` and `exec`s Java — replacing the `bash` process image and discarding the access token before any user-controlled server code runs.

> **Important:** Do **not** add the `hytale` egg feature to eggs that do not use the provided image/entrypoint, or your Hytale access token will be exposed to those containers.

## Building the Docker image

`docker/Dockerfile` and `docker/entrypoint.sh` are included if you want to build and push the image yourself (with the latest `release` build cached inside the image).

Copy the current **Hytale Access Token** from **Admin → Extensions → Hytale Auth** into a temporary file named `access_token`, then build from `docker/`:

```bash
docker buildx build \
  --no-cache \
  --secret id=access_token,src=access_token \
  --progress=plain \
  -t ghcr.io/yourorganization/hytale:latest \
  --push \
  --provenance false \
  ./docker
```

## Development

Build the extension archive locally:

```bash
python3 scripts/package.py
```

With the extension linked into a Calagopus panel checkout (`backend-extensions/dev_caloptreyx_hytaleauth` and `frontend/extensions/dev_caloptreyx_hytaleauth`):

```bash
# Frontend checks (from panel/frontend)
pnpm typecheck
pnpm exec oxlint extensions/dev_caloptreyx_hytaleauth
pnpm exec oxfmt --check extensions/dev_caloptreyx_hytaleauth
pnpm build

# Backend tests (from panel)
cargo test -p dev_caloptreyx_hytaleauth
```

## License

MIT
