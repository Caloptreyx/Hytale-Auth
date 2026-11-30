# Hytale Auth

A [Calagopus Panel](https://calagopus.com) extension that makes the Hytale logins of a server
painless. A new Hytale server needs a Hytale account twice: once for the downloader that fetches
the game files, and once for the server itself so players can join. Both are device code logins
printed in the console. This extension does two things:

- **Automatic login (0-click):** with a Hytale account linked in the panel, every start of a
  Hytale server is signed in by the panel, and on the Caloptreyx image the game files download
  with that account too. Nobody types `/auth login device` or logs in to the downloader.
- **Console helper:** whatever still needs a console login (the downloader's one-time login on
  other images, or a server without a linked account) becomes a card with a button above the
  console.

Package name: `dev.caloptreyx.hytaleauth` · Requires panel `>=1.2.10`

Made for servers on the Caloptreyx Hytale egg
([game-eggs `hytale/egg-hytale.yml`](https://github.com/Caloptreyx/game-eggs/tree/main/hytale),
image `ghcr.io/caloptreyx/games:hytale`), and works with any egg that runs `HytaleServer.jar`.

## Screenshots

**Console download login**: one-click Hytale login button, device code, and expiry timer shown above the console.

![Console download login card](docs/screenshots/console-download-login.png)

**Admin host account**: link a shared host Hytale account and control automatic sign-in policies.

![Admin host account linking](docs/screenshots/admin-host-linking.png)

**Account linking**: users can link their own Hytale account under **Account → Hytale Account**.

![User account Hytale linking](docs/screenshots/account-linking.png)

**Server settings**: toggle automatic Hytale sign-in per server.

![Server settings Hytale login card](docs/screenshots/server-settings.png)

## Console helper

Above the console of every Hytale server (a start command running `HytaleServer.jar`, or an image
named `hytale`), the extension reads the console output and shows what needs doing:

- **Download login.** On the first start the Hytale downloader prints a link and a code. The card
  shows a **Log in with Hytale** button (the link with the code already filled in), the code with
  a copy button, and a countdown until the code expires. Once the download starts, the card says
  so and goes away.
- **Server login.** When the server runs without a login, the card says that players cannot join
  and offers **Authenticate server**, which sends `/auth login device`. The server's link and code
  then show the same way. After the login went through, the card sends
  `/auth persistence Encrypted` by itself, so the server keeps its login, encrypted in its files,
  across restarts. A login typed by hand in the console is picked up too; the card then offers
  **Keep login after restarts**.
- **Profiles.** When the Hytale account has more than one game profile, the card lists them; a
  click sends `/auth select <number>`.
- **Status.** While the server runs, a slim line shows whether it is signed in, as which profile,
  how (device login, saved login, linked account) and whether the login is saved. **Check status**
  sends `/auth status`.
- **Failures.** An expired code, a cancelled or failed login and tokens the server rejected are
  shown with a way to try again.

Only links to Hytale's own pages (`https://…hytale.com/…`) are ever shown as links.

### Permissions

The card uses the panel's own permissions; the extension adds none for the helper:

- Seeing the card needs `control.read-console` (it reads the console output).
- **Authenticate server**, the profile buttons, **Keep login after restarts** and **Check status**
  send console commands and need `control.console`. Without it the card tells the user to ask
  someone who has console access.
- **Restart** (shown when the downloader's code expired) needs `control.restart`.

## Automatic login

An admin links a **host account** on the extension's page (Admin → Extensions → Hytale Auth).
Users may link **their own account** under Account → Hytale Account. At every start of a Hytale
server the panel picks the account:

1. the server owner's own account, when they linked one;
2. otherwise the host account.

An account that cannot be used (its login died, or no game profile is selected) is skipped, so
a user whose own login expired falls back to the host account. Servers with Auth Mode `offline`
(`AUTH_MODE` or `--auth-mode offline`) and servers whose automatic login was switched off get no
login. The server's settings page shows a **Hytale login** card with the switch (permission
`hytale-auth.manage`), the account the next start uses and how the last start went; the console
card says which account signed the running server in.

### How it works

This is the token passthrough of Hytale's
[Server Provider Authentication Guide](https://support.hytale.com/hc/en-us/articles/45328341414043-Server-Provider-Authentication-Guide)
(Method C). Linking runs the device code flow of the `hytale-server` OAuth client (scopes
`openid offline auth:server`) in the panel: the page shows the link and the code, polls at the
interval Hytale asks for, then loads the account's game profiles (the first is selected, others
can be chosen).

Wings fetches a server's configuration from the panel right before every start. The extension
hooks into that configuration (`RemoteApiServer`): when Wings reports the server as `starting`, it
creates a game session for the account's profile (`/game-session/new`) and adds
`HYTALE_SERVER_SESSION_TOKEN` and `HYTALE_SERVER_IDENTITY_TOKEN` to the container's environment.
`HytaleServer.jar` reads them by itself and starts in `EXTERNAL_SESSION` mode, refreshing the
session every hour while it runs. No egg or image change is needed for the login; the tokens are
never part of the start command, which the console echoes.

**Game files.** The guide lets the same tokens access the game assets, which is where the Hytale
downloader fetches the server from. At the same start the panel resolves the current build of the
server's patchline (`HYTALE_PATCHLINE`, `release` by default) and adds `HYTALE_DOWNLOAD_URL` (a
presigned link to the build's zip, valid for 6 hours, with no account credential in it),
`HYTALE_DOWNLOAD_VERSION`, `HYTALE_DOWNLOAD_SHA256` and `HYTALE_DOWNLOAD_PATCHLINE`. The
Caloptreyx image (`ghcr.io/caloptreyx/games:hytale`) downloads that zip, checks its SHA-256 and
skips the downloader, so a new server needs no downloader login; with `AUTO_UPDATE=1` it updates
the same way whenever the version changes. Other images ignore the variables. If resolving the
build fails (5 second limit), the server starts without them and the downloader runs as before.

The same configuration is built when the panel syncs a server to Wings (after schedule or
startup changes) and when Wings boots. Those get the tokens and download link the running
container already has, so a sync does not flag the server for a restart and no session is created
that no server uses. Wings also reports `starting` for as long as the server boots (and while it
downloads), so the session a start handed out, and its download link, are handed out again while
the session has more than 30 minutes left and the account and profile are unchanged (the panel
keeps a SHA-256 digest of it to recognise it). A quick restart reuses them too.

**Ending sessions.** `HytaleServer.jar` does not end a session it got from its environment when it
stops, and a session stays alive for as long as anyone holding its tokens refreshes it. So the
panel ends (`DELETE /game-session`) the session it minted for a server once no run of the server
uses it: at the next start that mints a new one, when the server is deleted, and when it finds the
server stopped (background task `hytale-auth-sessions`, every 5 minutes). Ended with the token it
was minted with, a session is over for every copy of its tokens, including refreshed ones. A
running server's session is never ended.

If anything fails (Hytale unreachable, the login expired, the session limit reached), the server
starts anyway, without tokens. The error is shown on the console card, the server's settings card
and the account, and the console helper takes over.

### Build cache

Each node keeps the current Hytale builds, so only the first server on a node downloads a new
version from Hytale; the others install it from their node. Nothing to set up: no mount, no node
software, no Wings configuration change.

- **Fill.** A start whose build the node does not have downloads it from Hytale as before, and the
  panel has Wings fetch the same zip into the node's cache in the background (Wings' remote
  download, `files/pull`). The panel checks the zip's SHA-256 against Hytale's manifest and keeps
  one build per patchline, deleting the older one.
- **Use.** Later starts on that node also get `HYTALE_CACHE_URL`: a Wings download link to the
  cached zip, signed by the panel like the file manager's downloads, for that one file, one
  download, within the hour. The Caloptreyx image fetches it first and checks it against
  `HYTALE_DOWNLOAD_SHA256`, which comes from Hytale's manifest through the panel, never from the
  node. If the link does not work (the node's address is unreachable from containers, for
  example) or the zip does not match, the image downloads from Hytale as before and says so in
  the console. Other images ignore the variable.
- **Check.** Cached builds are hashed again once a day (background task `hytale-auth-cache`); one
  that no longer matches is deleted and fetched again by the next start that needs it.

Where the files live: Wings binds a host directory into a container only when the node's
`allowed_mounts` (off limits to the panel) covers it, so the cache is not a mount. It is the files
of a **Hytale build cache** server the extension creates on each node the first time it needs one:
owned by the oldest admin account, suspended, never started, no allocation, no resource limits,
labelled `dev.caloptreyx.hytaleauth=build-cache`. Users cannot see or write it, so one tenant cannot
spoil another's install; admins see it in the server list. Deleting it, or **Clear** on the
extension's page, clears that node's cache.

The extension's page lists every node's cache: patchline, version, size, when it was cached, and
whether it is ready, downloading or failed (with the error). Turning **Cache the game files on each
node** off stops new fills and links; existing caches stay until cleared. Nodes whose Wings has
remote downloads disabled (`api.disable_remote_download`) show the fill as failed and keep
downloading from Hytale.

### What is stored, and how

| Data | Where | How |
| ---- | ----- | --- |
| Refresh token, access token | `dev_caloptreyx_hytaleauth_accounts` | encrypted with the panel's `APP_ENCRYPTION_KEY` (the panel's own encryption, as for node tokens) |
| Device code of a login in progress | `dev_caloptreyx_hytaleauth_links` | encrypted the same way, deleted when the login ends |
| Selected and available game profiles, status, last error | `dev_caloptreyx_hytaleauth_accounts` | plain |
| Automatic login switch, last start result (profile, time, error) | `dev_caloptreyx_hytaleauth_servers` | plain |
| Session token of the session a server's start got, and its SHA-256 digest | `dev_caloptreyx_hytaleauth_servers` | token encrypted like the refresh token, kept only to end the session; both cleared when it is ended |
| Per node: its cache server, and per patchline the cached build (version, SHA-256 from Hytale's manifest, size, state, times) | `dev_caloptreyx_hytaleauth_cache_servers`, `dev_caloptreyx_hytaleauth_cache_builds` | plain; the zips themselves are files of the node's cache server |

Tokens and device codes are never sent to the browser and never logged. The only tokens that leave
the panel are a server's game session tokens, in that server's container environment (see
[Security](#security)). The account's access and refresh tokens never reach a server.

Every OAuth refresh returns a new refresh token and invalidates the old one, so refreshes of one
account never overlap: one at a time per account inside the panel, and a row lock
(`SELECT … FOR UPDATE`) around each refresh for panels with several instances. The new tokens are
stored in the same transaction before the access token is used. Access tokens are reused until 5
minutes before they expire.

### Limits

- **Session limit.** A Hytale game license allows 500 servers running at the same time. Beyond
  that Hytale refuses new game sessions (HTTP 403); the server starts without a login and the
  error says so. Link another account (a user's own, or a second license as host account).
- **30 days.** A refresh token expires after 30 days unused. The panel renews every linked
  account that was not used for 7 days (hourly background task `hytale-auth-keepalive`), so this
  only happens when the panel itself is down that long, or the login is revoked. The account is
  then marked **Needs linking again** and servers fall back to the host account or the console.
- **Downloader.** Only the Caloptreyx image uses the panel's download link. On other images, or
  when the panel has no usable account for the server, the Hytale downloader runs and needs its
  own one-time login (it uses a different OAuth client, `hytale-downloader` with scope
  `auth:downloader`, which the `hytale-server` client cannot request); the console helper shows
  it, and afterwards the downloader renews its own credentials
  (`.hytale-downloader-credentials.json`).

### Security

What a server owner, or a subuser, can get of what the panel passes to a Hytale server. Checked on
panel 1.2.11 with a non-admin owner and a subuser with every server permission:

- **Panel and API: nothing.** The startup page and variables API, the server details, the activity
  log, the console (API and websocket) and this extension's own API never show the session tokens
  or the download link. They are added only to the configuration Wings fetches with its node
  token, which users cannot reach.
- **Server files: nothing.** `HytaleServer.jar` writes neither token, nor any credential file, to
  the server's files (logs, config, telemetry, world) when it signs in from its environment, so
  the file manager and backups (the same files) do not hold them either.
- **Code running in the server: the session tokens.** `HytaleServer.jar` reads
  `HYTALE_SERVER_SESSION_TOKEN` and `HYTALE_SERVER_IDENTITY_TOKEN` from its environment, so a plugin
  in `mods/`, or a replaced `Server/HytaleServer.jar` (anyone with file access can upload one), can
  read them. This is inherent to the guide's token passthrough (the `--session-token` option would
  put them in the process list instead), and the server also holds them in memory. The Caloptreyx
  image unsets the download variables before it starts the server and runs it as PID 1, so those
  are not readable from the server.
- **Startup command.** Keep custom startup commands off for the Hytale egg (the panel's default:
  no egg configuration allows them). Variable values cannot inject shell commands: the image
  expands them once, it does not evaluate them.

What someone can do with a copied session token: run a Hytale server signed in as the account's
game profile, and refresh the session (`/game-session/refresh` with the session token itself) to
keep it alive past its hour, for as long as the panel does not end it. It cannot reach the account
(profiles, game assets, new sessions: Hytale answers 403) and holds no OAuth token. It uses no
session slot beyond the server's own: refreshing keeps the same session.

So the host account signs in servers whose owners can upload plugins or files: **any such owner
can use the host account's game session while their server runs**, and until the panel ends it
(within 5 minutes after the server stops). If that is not acceptable, turn **Use the host account**
off and let users link their own accounts, so each server only ever holds its owner's session.

### Settings and permissions

- Admin page: **Use the host account**, **Let users link their own account** and **Cache the game
  files on each node** (all on by default). Reading needs `extensions.read`; changing, linking the
  host account and clearing a node's cache need `extensions.manage`.
- Server permission `hytale-auth.manage`: turn the automatic login of a server on or off. Owners
  always have it, so a server owner can switch it off and sign in with `/auth login device` in the
  console instead (the console helper does that), for example to sign in with their own account.
- Any user may link their own account while the setting allows it; it signs in only the servers
  they own.

### API

| Method and path | Purpose |
| --------------- | ------- |
| `GET/PUT /api/admin/extensions/dev.caloptreyx.hytaleauth/settings` | settings |
| `GET/DELETE …/host`, `POST/DELETE …/host/link`, `POST …/host/link/poll`, `PUT …/host/profile`, `POST …/host/profiles` | host account: show, unlink, start or cancel a login, poll it, select a profile, reload profiles |
| the same under `/api/client/hytale-auth/account` | the user's own account |
| `GET /api/client/servers/{server}/hytale-auth/status`, `PUT …/automatic` | a server's login status and switch |
| `GET /api/admin/extensions/dev.caloptreyx.hytaleauth/cache`, `DELETE …/cache/{node}` | the nodes' build caches; clear one (deletes its cache server) |

## Development

Pure logic lives in `frontend/src/lib`; the console fixtures in `tests/fixtures` are recorded in
the formats the Hytale downloader and server print. From the repository:

```sh
node --test "tests/*.test.ts"
```

With the frontend linked into a panel checkout (`frontend/extensions/dev_caloptreyx_hytaleauth`):
`pnpm typecheck`, `pnpm exec oxlint extensions/dev_caloptreyx_hytaleauth` and
`pnpm exec oxfmt --check extensions/dev_caloptreyx_hytaleauth`. Every push runs the full check
(typecheck, lint, format, frontend build, these tests and `cargo test`) on Blacksmith through
`.github/workflows/check.yml`.

`python3 scripts/package.py` builds `dist/dev_caloptreyx_hytaleauth.c7s.zip` for installing by
hand; releases get the panel's own export from `.github/workflows/release.yml`.

## License

MIT
