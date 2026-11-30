//! Signs Hytale servers in when they start (Method C of Hytale's provider guide: token
//! passthrough). Wings fetches a server's configuration from the panel right before every start;
//! a `RemoteApiServer` hook adds a fresh game session of the linked account to its environment as
//! `HYTALE_SERVER_SESSION_TOKEN` and `HYTALE_SERVER_IDENTITY_TOKEN`, which `HytaleServer.jar`
//! reads by itself. No egg or image change is needed, and the tokens never appear in the start
//! command the console echoes.
//!
//! The same configuration is also built when the panel syncs a server to Wings (schedule and
//! startup changes, …) and when Wings boots. Only a start may get a new session: Wings reports
//! the server as `starting` while it fetches the configuration for a start. Any other time the
//! tokens the running container already has are passed on unchanged, so a sync does not flag the
//! server for a restart, and no session is minted that no server would use.
//!
//! `starting` also lasts while the server boots (and while the downloader waits for its login), so
//! a sync can arrive then too. The session the container got is therefore reused while it has more
//! than [`REUSE_MARGIN`] left and is still the one of the chosen account and profile; that also
//! covers quick restarts. A start that mints a new session ends the previous one, which belonged
//! to a run that is over; `sessions` ends the rest (stopped and deleted servers).
//!
//! The same start also gets the game files without the downloader's own login: the guide lets
//! the account's tokens access the game assets, so the panel resolves the current build of the
//! server's patchline and passes a presigned link to its zip (no account credential in it) with
//! its version and checksum as `HYTALE_DOWNLOAD_*`. The Caloptreyx image fetches that instead of
//! running the downloader; other images ignore it. When the server's node has that build in its
//! cache (`cache`), the start also gets a link to the node's copy, which the image tries first.
//!
//! Whatever goes wrong here, the server still starts: without tokens, and the console helper takes
//! over. An error from the hook would fail Wings' request and the start with it.
use crate::{
    accounts::{self, AccessError},
    cache,
    hytale::{self, GameDownload, GameSession, HytaleError, Secret},
    servers, sessions, settings,
};
use compact_str::CompactString;
use indexmap::IndexMap;
use shared::{
    State,
    crypt::token_digest,
    models::server::{RemoteApiServer, Server},
};
use std::time::Duration;

pub const SESSION_ENV: &str = "HYTALE_SERVER_SESSION_TOKEN";
pub const IDENTITY_ENV: &str = "HYTALE_SERVER_IDENTITY_TOKEN";
pub const DOWNLOAD_URL_ENV: &str = "HYTALE_DOWNLOAD_URL";
pub const DOWNLOAD_VERSION_ENV: &str = "HYTALE_DOWNLOAD_VERSION";
pub const DOWNLOAD_SHA256_ENV: &str = "HYTALE_DOWNLOAD_SHA256";
pub const DOWNLOAD_PATCHLINE_ENV: &str = "HYTALE_DOWNLOAD_PATCHLINE";
pub const CACHE_URL_ENV: &str = "HYTALE_CACHE_URL";

/// Wings waits for the configuration; a slow Hytale must not hold the start up for long.
const HOOK_TIMEOUT: Duration = Duration::from_secs(15);
const WINGS_TIMEOUT: Duration = Duration::from_secs(4);
/// The download is optional: it gets this long, so it cannot cost the start its login.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(5);
/// A session handed out at a start is handed out again while it has this much left: the server
/// refreshes it 5 minutes before it expires, so until then it is exactly as minted.
const REUSE_MARGIN: chrono::Duration = chrono::Duration::minutes(30);

/// What the server gets: the session and identity token, and the build to download, if any.
#[derive(Default)]
pub struct Plan {
    tokens: Option<(Secret, Secret)>,
    download: Option<GameDownload>,
}

impl Plan {
    fn apply(self, environment: &mut IndexMap<CompactString, serde_json::Value>) {
        let mut set = |name: &str, value: &str| {
            environment.insert(name.into(), serde_json::Value::String(value.to_string()));
        };
        if let Some((session, identity)) = self.tokens {
            set(SESSION_ENV, session.expose());
            set(IDENTITY_ENV, identity.expose());
        }
        if let Some(download) = self.download {
            set(DOWNLOAD_URL_ENV, download.url.expose());
            set(DOWNLOAD_VERSION_ENV, &download.version);
            set(DOWNLOAD_SHA256_ENV, &download.sha256);
            set(DOWNLOAD_PATCHLINE_ENV, &download.patchline);
            if let Some(cache) = &download.cache {
                set(CACHE_URL_ENV, cache.expose());
            }
        }
    }
}

pub fn register() {
    RemoteApiServer::mutate(
        |server, state| Box::pin(async move { Ok(plan(state, server).await) }),
        |remote, plan: Plan, _state| {
            plan.apply(&mut remote.settings.environment);
            Ok(())
        },
    );
}

/// Whether a server runs Hytale: `HytaleServer.jar` in its start command, or an image named
/// `hytale` (the Caloptreyx egg's `ghcr.io/caloptreyx/games:hytale`). The frontend uses the same
/// rule (`frontend/src/lib/console.ts`).
pub fn is_hytale(startup: &str, image: &str) -> bool {
    if startup.contains("HytaleServer.jar") {
        return true;
    }
    let image = image.to_ascii_lowercase();
    image.match_indices("hytale").any(|(start, word)| {
        let before = image[..start].chars().next_back();
        let after = image[start + word.len()..].chars().next();
        before.is_none_or(|c| matches!(c, '/' | ':' | '_' | '-'))
            && after.is_none_or(|c| matches!(c, '/' | ':' | '_' | '@' | '-'))
    })
}

async fn plan(state: &State, server: &Server) -> Plan {
    if !is_hytale(&server.startup, &server.image) || cache::is_cache_server(server) {
        return Plan::default();
    }
    match tokio::time::timeout(HOOK_TIMEOUT, decide(state, server)).await {
        Ok(Ok(plan)) => plan,
        Ok(Err(err)) => {
            tracing::warn!(server = %server.uuid, "Hytale Auth: no automatic login: {err:#}");
            Plan::default()
        }
        Err(_) => {
            tracing::warn!(server = %server.uuid, "Hytale Auth: no automatic login: timed out");
            Plan::default()
        }
    }
}

/// The value of one of the server's egg variables.
async fn variable(
    state: &State,
    server: &Server,
    name: &str,
) -> Result<Option<String>, sqlx::Error> {
    let value: Option<Option<String>> = sqlx::query_scalar(
        "SELECT COALESCE(server_variables.value, nest_egg_variables.default_value)
         FROM nest_egg_variables
         LEFT JOIN server_variables ON server_variables.variable_uuid = nest_egg_variables.uuid
             AND server_variables.server_uuid = $1
         WHERE nest_egg_variables.egg_uuid = $2 AND nest_egg_variables.env_variable = $3",
    )
    .bind(server.uuid)
    .bind(server.egg.uuid)
    .bind(name)
    .fetch_optional(state.database.read())
    .await?;
    Ok(value.flatten())
}

/// `--auth-mode offline` needs no login.
async fn offline(state: &State, server: &Server) -> Result<bool, sqlx::Error> {
    if server.startup.contains("--auth-mode offline") {
        return Ok(true);
    }
    Ok(variable(state, server, "AUTH_MODE")
        .await?
        .is_some_and(|mode| mode.trim().eq_ignore_ascii_case("offline")))
}

async fn decide(state: &State, server: &Server) -> Result<Plan, anyhow::Error> {
    let db = &state.database;
    if !servers::automatic(db, server.uuid).await? || offline(state, server).await? {
        return Ok(Plan::default());
    }
    let settings = settings::load(state).await?;
    let (own, host) = accounts::for_owner(db, server.owner.uuid).await?;
    let Some((source, account)) = accounts::choose(&settings, true, own.as_ref(), host.as_ref())
    else {
        return Ok(Plan::default());
    };
    let wings = match wings_view(state, server).await {
        Ok(view) => view,
        Err(err) => {
            // Wings booting or the server not on the node yet: nothing is starting
            tracing::debug!(server = %server.uuid, "Hytale Auth: no power state from Wings: {err:#}");
            return Ok(Plan::default());
        }
    };
    if wings.state != "starting" {
        return Ok(wings.plan);
    }

    let profile = account
        .profile
        .clone()
        .ok_or_else(|| anyhow::anyhow!("the account has no game profile"))?;
    // the session the container had: its previous run's, or this start's when Wings fetches the
    // configuration again during the boot
    let container_digest = wings
        .plan
        .tokens
        .as_ref()
        .map(|(session, _)| token_digest(session.expose()));
    let reused = match &container_digest {
        Some(digest) => {
            servers::reusable(
                db,
                server.uuid,
                account.id,
                &profile.username,
                digest,
                REUSE_MARGIN,
            )
            .await?
        }
        None => false,
    };
    let tokens = if reused {
        wings.plan.tokens
    } else {
        // The previous run is over: end its session. Only that one, not one minted for this start
        // by a configuration fetch running at the same time.
        if let Some(digest) = &container_digest
            && let Some(stored) =
                servers::take_session(db, server.uuid, Some(digest.as_str())).await?
        {
            sessions::end_later(state, server.uuid, stored.token);
        }
        match mint(state, account.id, profile.uuid).await {
            Ok(session) => {
                let encrypted = db
                    .encrypt(session.session_token.expose().to_string())
                    .await?;
                servers::record_session(
                    db,
                    server.uuid,
                    source,
                    account.id,
                    &profile.username,
                    &token_digest(session.session_token.expose()),
                    &encrypted,
                    session.expires_at,
                )
                .await?;
                if account.error.is_some() {
                    accounts::clear_error(db, account.id).await?;
                }
                Some((session.session_token, session.identity_token))
            }
            Err(AccessError::Hytale(err)) => {
                tracing::warn!(
                    "Hytale Auth: server {} starts without a login ({}, account {}): {}",
                    server.uuid,
                    err.code(),
                    account.id,
                    err.message()
                );
                servers::record_error(db, server.uuid, source, account.id, &err).await;
                if !matches!(err, HytaleError::Relink(_)) {
                    accounts::record_error(db, account.id, &err).await;
                }
                return Ok(Plan::default());
            }
            Err(AccessError::Panel(err)) => return Err(err),
        }
    };
    let previous = if reused { wings.plan.download } else { None };
    Ok(Plan {
        tokens,
        download: download(state, server, account.id, previous).await,
    })
}

/// The current build of the server's patchline (`HYTALE_PATCHLINE`, `release` by default).
/// Optional: without it the image runs the downloader as before. While the start's session is
/// reused, so is its link (valid for hours), for the same reason: a sync during the boot must not
/// change the container's environment.
async fn download(
    state: &State,
    server: &Server,
    account: uuid::Uuid,
    previous: Option<GameDownload>,
) -> Option<GameDownload> {
    let patchline = match variable(state, server, "HYTALE_PATCHLINE").await {
        Ok(value) => value
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "release".into()),
        Err(err) => {
            tracing::warn!(server = %server.uuid, "Hytale Auth: no game download: {err}");
            return None;
        }
    };
    if !hytale::valid_patchline(&patchline) {
        return None;
    }
    if let Some(previous) = previous
        && previous.patchline == patchline
    {
        return Some(previous);
    }
    // usually the access token the session was just minted with. Not under the timeout below: a
    // refresh must never be cut off halfway, or the rotated refresh token would be lost.
    let access = match accounts::access_token(state, account, false).await {
        Ok(access) => access,
        Err(AccessError::Hytale(err)) => {
            tracing::warn!(server = %server.uuid, "Hytale Auth: no game download: {err}");
            return None;
        }
        Err(AccessError::Panel(err)) => {
            tracing::warn!(server = %server.uuid, "Hytale Auth: no game download: {err:#}");
            return None;
        }
    };
    match tokio::time::timeout(
        DOWNLOAD_TIMEOUT,
        hytale::game_download(&state.client, &access, &patchline),
    )
    .await
    {
        Ok(Ok(mut download)) => {
            download.cache = cache::link(state, server, &download).await;
            Some(download)
        }
        Ok(Err(err)) => {
            tracing::warn!(server = %server.uuid, "Hytale Auth: no game download for {patchline}: {err}");
            None
        }
        Err(_) => {
            tracing::warn!(server = %server.uuid, "Hytale Auth: no game download for {patchline}: timed out");
            None
        }
    }
}

async fn mint(
    state: &State,
    account: uuid::Uuid,
    profile: uuid::Uuid,
) -> Result<GameSession, AccessError> {
    let access = accounts::access_token(state, account, false).await?;
    match hytale::new_game_session(&state.client, &access, profile).await {
        // an access token revoked before its time: refresh once and try again
        Err(HytaleError::Relink(_)) => {
            let access = accounts::access_token(state, account, true).await?;
            Ok(hytale::new_game_session(&state.client, &access, profile).await?)
        }
        result => Ok(result?),
    }
}

/// The server as Wings has it right now.
struct WingsView {
    state: String,
    /// The tokens and download its configuration (the running container's environment) carries.
    plan: Plan,
}

/// Reads Wings' answer leniently: only the power state and our environment variables matter, and
/// the rest of the payload differs between Wings versions.
fn parse_wings_view(value: &serde_json::Value) -> Option<WingsView> {
    let state = value.get("state")?.as_str()?.to_string();
    let environment = value
        .get("configuration")
        .and_then(|c| c.get("environment"));
    let text = |name: &str| {
        environment
            .and_then(|env| env.get(name))
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let tokens = text(SESSION_ENV)
        .zip(text(IDENTITY_ENV))
        .map(|(session, identity)| (Secret::new(session), Secret::new(identity)));
    let download = match (
        text(DOWNLOAD_URL_ENV),
        text(DOWNLOAD_VERSION_ENV),
        text(DOWNLOAD_SHA256_ENV),
        text(DOWNLOAD_PATCHLINE_ENV),
    ) {
        (Some(url), Some(version), Some(sha256), Some(patchline)) => Some(GameDownload {
            patchline,
            version,
            sha256,
            url: Secret::new(url),
            cache: text(CACHE_URL_ENV).map(Secret::new),
        }),
        _ => None,
    };
    Some(WingsView {
        state,
        plan: Plan { tokens, download },
    })
}

async fn wings_view(state: &State, server: &Server) -> Result<WingsView, anyhow::Error> {
    let node = server.node.fetch_cached(&state.database).await?;
    let token = node.token.decrypt(&state.database).await?;
    let value: serde_json::Value = state
        .client
        .get(node.url(&format!("/api/servers/{}", server.uuid)))
        .timeout(WINGS_TIMEOUT)
        .bearer_auth(token.as_str())
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    parse_wings_view(&value).ok_or_else(|| anyhow::anyhow!("Wings sent no power state"))
}

/// The server's power state on its node (`offline`, `starting`, `running`, `stopping`).
pub async fn power_state(state: &State, server: &Server) -> Result<String, anyhow::Error> {
    Ok(wings_view(state, server).await?.state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hytale_servers_are_recognised_like_the_frontend_does() {
        let java = "java -Xms128M -jar Server/HytaleServer.jar --assets Assets.zip";
        assert!(is_hytale(java, "ghcr.io/caloptreyx/java:25"));
        assert!(is_hytale("./start.sh", "ghcr.io/caloptreyx/games:hytale"));
        assert!(is_hytale("./start.sh", "ghcr.io/example/hytale:latest"));
        assert!(!is_hytale(
            "java -jar server.jar",
            "ghcr.io/ptero-eggs/yolks:java_21"
        ));
        assert!(!is_hytale("java -jar server.jar", "example/hytalesque:1"));
    }

    #[test]
    fn tokens_go_into_the_environment_only_when_there_are_some() {
        let mut environment = IndexMap::new();
        environment.insert(CompactString::from("AUTH_MODE"), "authenticated".into());
        Plan::default().apply(&mut environment);
        assert_eq!(environment.len(), 1);
        Plan {
            tokens: Some((Secret::new("eyJ.session"), Secret::new("eyJ.identity"))),
            download: None,
        }
        .apply(&mut environment);
        assert_eq!(environment[SESSION_ENV], "eyJ.session");
        assert_eq!(environment[IDENTITY_ENV], "eyJ.identity");
        assert_eq!(environment["AUTH_MODE"], "authenticated");
        assert!(!environment.contains_key(DOWNLOAD_URL_ENV));

        Plan {
            tokens: None,
            download: Some(GameDownload {
                patchline: "release".into(),
                version: "0.7.7".into(),
                sha256: "ab".repeat(32),
                url: Secret::new("https://assets.example/builds/release/0.7.7.zip?sig=1"),
                cache: None,
            }),
        }
        .apply(&mut environment);
        assert_eq!(
            environment[DOWNLOAD_URL_ENV],
            "https://assets.example/builds/release/0.7.7.zip?sig=1"
        );
        assert_eq!(environment[DOWNLOAD_VERSION_ENV], "0.7.7");
        assert_eq!(environment[DOWNLOAD_PATCHLINE_ENV], "release");
        assert!(!environment.contains_key(CACHE_URL_ENV));

        Plan {
            tokens: None,
            download: Some(GameDownload {
                patchline: "release".into(),
                version: "0.7.7".into(),
                sha256: "ab".repeat(32),
                url: Secret::new("https://assets.example/builds/release/0.7.7.zip?sig=1"),
                cache: Some(Secret::new(
                    "https://node.example:8080/download/file?token=t",
                )),
            }),
        }
        .apply(&mut environment);
        assert_eq!(
            environment[CACHE_URL_ENV],
            "https://node.example:8080/download/file?token=t"
        );
    }

    #[test]
    fn wings_answers_are_read_leniently() {
        let starting = serde_json::json!({
            "state": "starting",
            "is_suspended": false,
            "configuration": { "environment": {
                "AUTH_MODE": "authenticated",
                SESSION_ENV: "old.session",
                IDENTITY_ENV: "old.identity",
                DOWNLOAD_URL_ENV: "https://assets.example/x.zip?sig=1",
                DOWNLOAD_VERSION_ENV: "0.7.7",
                DOWNLOAD_SHA256_ENV: "ab",
                DOWNLOAD_PATCHLINE_ENV: "release",
                CACHE_URL_ENV: "https://node.example:8080/download/file?token=t",
            }},
        });
        let view = parse_wings_view(&starting).unwrap();
        assert_eq!(view.state, "starting");
        let (session, identity) = view.plan.tokens.unwrap();
        assert_eq!(session.expose(), "old.session");
        assert_eq!(identity.expose(), "old.identity");
        let download = view.plan.download.unwrap();
        assert_eq!(download.url.expose(), "https://assets.example/x.zip?sig=1");
        assert_eq!(download.version, "0.7.7");
        // a sync during the boot passes the start's cache link on unchanged
        assert_eq!(
            download.cache.unwrap().expose(),
            "https://node.example:8080/download/file?token=t"
        );

        let running = serde_json::json!({ "state": "running", "configuration": {} });
        let view = parse_wings_view(&running).unwrap();
        assert!(view.plan.tokens.is_none());
        assert!(view.plan.download.is_none());

        // one token alone, or part of a download, is not passed on
        let half = serde_json::json!({ "state": "running", "configuration": { "environment": {
            SESSION_ENV: "x",
            DOWNLOAD_URL_ENV: "https://assets.example/x.zip",
            CACHE_URL_ENV: "https://node.example:8080/download/file?token=t",
        } } });
        let view = parse_wings_view(&half).unwrap();
        assert!(view.plan.tokens.is_none());
        assert!(view.plan.download.is_none());
        assert!(parse_wings_view(&serde_json::json!({ "error": "not found" })).is_none());
    }
}
