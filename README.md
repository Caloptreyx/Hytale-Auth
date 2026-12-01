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

## How it works

1. The access and refresh tokens are kept in the panel's settings store, encrypted with the panel's
   `APP_ENCRYPTION_KEY`. They are never logged.
2. Every 30 minutes the `hytale-auth-refresh` task (primary panel instance only) trades the refresh
   token for a new token pair, so the access token handed to servers is never more than 30 minutes old.
3. When Wings loads a server whose egg has the `hytale` feature, the extension adds the access token as
   `HYTALE_TOKEN` and the profile UUID as `HYTALE_PROFILE` to the server's environment.
4. The image `ghcr.io/caloptreyx/hytale-auth` (built from `docker/`) uses them at start, before any
   server code runs: the Hytale downloader installs or updates the server with the token (no console
   login), and a game session is created at `sessions.hytale.com`. The server gets only the session
   (`HYTALE_SERVER_SESSION_TOKEN`, `HYTALE_SERVER_IDENTITY_TOKEN`) and boots signed in.

The egg's **Update On Start**, **Sign In Automatically** and **Patchline** variables switch the download,
the automatic sign-in and the patchline.

## Security

- The account token stays out of the server process. The entrypoint unsets `HYTALE_TOKEN` and
  `HYTALE_PROFILE`, then `exec`s Java, which replaces the shell and its environment. The image runs the
  entrypoint as PID 1 without an init process, so no process keeps the environment the container
  started with. The downloader gets the token through a temporary file that is deleted before the
  server starts, and `curl` reads it from stdin, not from its command line.
- The session and identity tokens do reach the server (Hytale's server reads them from its
  environment), so plugins can read them while the server runs. They sign in that one server only and
  are not the account token.
- Anyone who can inspect a server's container on the node (Docker access) can read the access token
  it was started with, until that token expires.

> **Important:** only eggs that use `ghcr.io/caloptreyx/hytale-auth` may have the `hytale` feature.
> Any other image receives the access token in its environment and can hand it to the server.

## The image

`.github/workflows/image.yml` builds `docker/` and pushes `ghcr.io/caloptreyx/hytale-auth`: `latest` from
`main`, `X.Y.Z` and `X.Y` from release tags. It is Java 25 (`ghcr.io/caloptreyx/java:25`) with the
entrypoint. It contains no game files and no downloader: the egg's installer fetches the downloader
(the entrypoint does too when it is missing), and the server is downloaded on start.
To use your own registry, build `docker/` as is and change the image in the egg:

```bash
docker buildx build --platform linux/amd64 -t registry.example.com/hytale-auth:latest --push ./docker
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
