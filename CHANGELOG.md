# Changelog

## 0.1.0

- Console helper for Hytale servers: the downloader's first-start login and the server's
  `/auth login device` login become a card above the console with a **Log in with Hytale** button,
  the code with a copy button and an expiry countdown, then a success or failure message.
- **Authenticate server** sends `/auth login device` and, once the login went through,
  `/auth persistence Encrypted`, so the login survives restarts.
- Game profile choice (`/auth select`), the server's login status and **Check status**
  (`/auth status`).
- Automatic login: a host account linked by an admin, and accounts users link for the servers they
  own (theirs wins), sign every start of a Hytale server in. The panel creates a game session when
  Wings starts the server and passes it as `HYTALE_SERVER_SESSION_TOKEN` and
  `HYTALE_SERVER_IDENTITY_TOKEN`; no egg or image change. Linking runs Hytale's device code flow in
  the panel, with profile choice, unlinking and linking again.
- Game files without a downloader login: at the same start the panel resolves the current build of
  the server's patchline with the linked account and passes a presigned link to its zip, its
  version and SHA-256 as `HYTALE_DOWNLOAD_*`. The Caloptreyx Hytale image downloads and checks it
  instead of running the downloader; other images ignore it.
- Refresh and access tokens are stored encrypted with the panel's key, never sent to the browser or
  logged, and rotated one refresh at a time per account (row lock across panel instances). Idle
  logins are renewed weekly so they do not expire after 30 days.
- The panel ends the game session it minted for a server (`DELETE /game-session`) once no run of
  the server uses it: at the next start that mints a new one, when the server is deleted, and
  within 5 minutes of the server stopping. `HytaleServer.jar` does not end it itself, and a copied
  session token could otherwise be refreshed for as long as its holder liked. The session token is
  kept encrypted for that, and cleared once the session is ended.
- README: a Security section on what server owners and plugins can read of what the panel passes
  to a server, and what that means for the host account.
- Errors (login expired, session limit reached, Hytale unreachable) are shown on the account, the
  server's settings card and the console card; the server starts without a login and the console
  helper takes over.
- Server permission `hytale-auth.manage` for the per-server switch; admin settings for the host
  account and for users' own accounts.
