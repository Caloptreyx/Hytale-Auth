//! Per-node build cache: every node keeps the current Hytale server builds (1.7 GB zips), so a
//! server installs a new build from its own node instead of downloading it from Hytale again.
//!
//! The cache cannot be a mount: Wings binds a host directory into a container only when the
//! node's `allowed_mounts` covers it, and that part of the Wings configuration is off limits to
//! the panel. So it is the files of a hidden server the extension creates on each node that
//! needs one: owned by an admin, suspended, never started, no allocation, labelled [`LABEL`].
//! Tenants cannot reach it; they never write the cache.
//!
//! - **Fill:** a start on a node that lacks the build its patchline needs downloads from Hytale
//!   as before, and the panel has Wings fetch the same zip into the cache server in the
//!   background (`files/pull`). The panel checks its SHA-256 against Hytale's manifest and keeps
//!   only that build per patchline.
//! - **Use:** later starts get `HYTALE_CACHE_URL`, a Wings download link to the cached zip: valid
//!   for one download within the hour, for that file only. The Caloptreyx image fetches it
//!   first and checks it against `HYTALE_DOWNLOAD_SHA256`, which comes from Hytale's manifest
//!   through the panel, never from the node. Unreachable or different, the image downloads from
//!   Hytale as before.
//! - **Check:** every cached build is hashed again once a day; one that no longer matches is
//!   dropped and fetched again at the next start that needs it.
//!
//! Nothing here can stop a start: every failure only means the server downloads from Hytale.
use crate::{
    hytale::{GameDownload, Secret},
    settings,
};
use chrono::{DateTime, Utc};
use compact_str::{CompactString, ToCompactString};
use indexmap::IndexMap;
use serde::Serialize;
use shared::{
    State,
    database::Database,
    jwt::BasePayload,
    models::{
        ByUuid, CreatableModel, DeletableModel, UpdatableModel,
        node::Node,
        server::{
            AdminApiServerLimits, ApiServerFeatureLimits, CreateServerOptions, DeleteServerOptions,
            Server, UpdateServerOptions,
        },
    },
};
use sqlx::Row;
use std::{collections::HashMap, time::Duration};
use uuid::Uuid;
use wings_api::client::{ApiHttpError, WingsClient};

/// The label (key and value) that marks a cache server.
pub const LABEL: &str = "dev.caloptreyx.hytaleauth";
const LABEL_VALUE: &str = "build-cache";

const FILLING: &str = "filling";
const READY: &str = "ready";
const FAILED: &str = "failed";

/// A fill that has not finished after this long is given up, and the next start tries again.
const FILL_STALE: chrono::Duration = chrono::Duration::hours(1);
/// A build that failed to fill is tried again after this long.
const RETRY_AFTER: chrono::Duration = chrono::Duration::hours(1);
/// How often the panel asks Wings whether a fill finished.
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// Wings may still be setting up a cache server it was just told about.
const NEW_SERVER_ATTEMPTS: u32 = 6;
const NEW_SERVER_WAIT: Duration = Duration::from_secs(5);
/// A download link to a cached build is valid this long, and for one download.
const LINK_LIFETIME: i64 = 60 * 60;
/// Cached builds are hashed again when their last check is this old.
const VERIFY_AFTER: chrono::Duration = chrono::Duration::days(1);
/// How often the background task looks for builds to check.
pub const VERIFY_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Only one cache server is created at a time, so one node never gets two.
static CREATE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn is_cache_server(server: &Server) -> bool {
    server
        .labels
        .get(LABEL)
        .is_some_and(|value| value == LABEL_VALUE)
}

/// Where a build lives in the cache server: one directory per patchline.
fn build_path(patchline: &str, version: &str) -> String {
    format!("{patchline}/{version}.zip")
}

#[derive(Debug, Clone, Serialize)]
pub struct Build {
    pub patchline: String,
    pub version: String,
    pub sha256: String,
    pub size: Option<i64>,
    /// `filling`, `ready` or `failed`
    pub state: String,
    pub error: Option<String>,
    /// When the fill started.
    pub started: DateTime<Utc>,
    pub filled: Option<DateTime<Utc>>,
    /// When the panel last checked the cached file against its SHA-256.
    pub verified: Option<DateTime<Utc>>,
}

fn build_from_row(row: &sqlx::postgres::PgRow) -> Result<Build, sqlx::Error> {
    Ok(Build {
        patchline: row.try_get("patchline")?,
        version: row.try_get("version")?,
        sha256: row.try_get("sha256")?,
        size: row.try_get("size")?,
        state: row.try_get("state")?,
        error: row.try_get("error")?,
        started: row.try_get("started")?,
        filled: row.try_get("filled")?,
        verified: row.try_get("verified")?,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    /// The node has the build: hand out a link to it.
    Use,
    /// A fill is running, or failed a moment ago.
    Wait,
    /// Fetch the build into the node's cache.
    Fill,
}

/// What a start does about the node's cache, given the build it needs. Mirrors the conditions
/// under which [`claim`] takes a fill over.
fn action(build: Option<&Build>, version: &str, sha256: &str, now: DateTime<Utc>) -> Action {
    let Some(build) = build else {
        return Action::Fill;
    };
    let same = build.version == version && build.sha256 == sha256;
    match build.state.as_str() {
        READY if same => Action::Use,
        FILLING if now - build.started < FILL_STALE => Action::Wait,
        FAILED if same && now - build.started < RETRY_AFTER => Action::Wait,
        _ => Action::Fill,
    }
}

async fn cache_server_of(db: &Database, node: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT server_uuid FROM dev_caloptreyx_hytaleauth_cache_servers WHERE node_uuid = $1",
    )
    .bind(node)
    .fetch_optional(db.read())
    .await
}

async fn build_of(
    db: &Database,
    node: Uuid,
    patchline: &str,
) -> Result<Option<Build>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT patchline, version, sha256, size, state, error, started, filled, verified
         FROM dev_caloptreyx_hytaleauth_cache_builds WHERE node_uuid = $1 AND patchline = $2",
    )
    .bind(node)
    .bind(patchline)
    .fetch_optional(db.read())
    .await?;
    row.as_ref().map(build_from_row).transpose()
}

/// The cache's link to this start's build, if the server's node has it. Otherwise the node's
/// cache starts fetching the build in the background, and the server downloads from Hytale.
pub async fn link(state: &State, server: &Server, download: &GameDownload) -> Option<Secret> {
    match try_link(state, server, download).await {
        Ok(link) => link,
        Err(err) => {
            tracing::warn!(server = %server.uuid, "Hytale Auth: no build cache for this start: {err:#}");
            None
        }
    }
}

async fn try_link(
    state: &State,
    server: &Server,
    download: &GameDownload,
) -> Result<Option<Secret>, anyhow::Error> {
    if !settings::load(state).await?.build_cache {
        return Ok(None);
    }
    let db = &state.database;
    let node = server.node.uuid;
    let cache_server = cache_server_of(db, node).await?;
    let build = match cache_server {
        Some(_) => build_of(db, node, &download.patchline).await?,
        None => None,
    };
    match (
        action(
            build.as_ref(),
            &download.version,
            &download.sha256,
            Utc::now(),
        ),
        cache_server,
    ) {
        (Action::Use, Some(cache_server)) => {
            let node = server.node.fetch_cached(db).await?;
            // absolute, as the file manager's download links have it
            let path = format!("/{}", build_path(&download.patchline, &download.version));
            Ok(Some(
                download_link(state, &node, cache_server, &path).await?,
            ))
        }
        (Action::Wait, _) => Ok(None),
        _ => {
            let template = Template {
                node,
                egg: server.egg.uuid,
                image: server.image.clone(),
            };
            fill_later(state, template, download.clone());
            Ok(None)
        }
    }
}

/// A single-use Wings link to one file of the cache server, the same kind the panel's file
/// manager hands out for downloads.
async fn download_link(
    state: &State,
    node: &Node,
    cache_server: Uuid,
    path: &str,
) -> Result<Secret, anyhow::Error> {
    #[derive(Serialize)]
    struct FileDownloadJwt<'a> {
        #[serde(flatten)]
        base: BasePayload,
        file_path: &'a str,
        ignored_files: &'a [CompactString],
        server_uuid: Uuid,
        unique_id: Uuid,
        credential: Option<Uuid>,
    }

    let now = Utc::now().timestamp();
    let token = node
        .create_jwt(
            &state.database,
            &state.jwt,
            &FileDownloadJwt {
                base: BasePayload {
                    scope: "file-download".into(),
                    issuer: "panel".into(),
                    subject: None,
                    audience: Vec::new(),
                    expiration_time: Some(now + LINK_LIFETIME),
                    not_before: None,
                    issued_at: Some(now),
                    jwt_id: Uuid::new_v4().to_compact_string(),
                },
                file_path: path,
                ignored_files: &[],
                server_uuid: cache_server,
                unique_id: Uuid::new_v4(),
                credential: None,
            },
        )
        .await?;
    // the node's own address (not the panel's Wings proxy): the server downloads from its node
    let mut url = node.public_url.clone().unwrap_or_else(|| node.url.clone());
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("the node's URL cannot take a path"))?
        .pop_if_empty()
        .extend(["download", "file"]);
    url.query_pairs_mut().clear().append_pair("token", &token);
    Ok(Secret::new(url.to_string()))
}

/// What a new cache server is made of: the node, and the egg and image of the server whose start
/// asked for it (never started, but a server needs both).
struct Template {
    node: Uuid,
    egg: Uuid,
    image: CompactString,
}

fn fill_later(state: &State, template: Template, download: GameDownload) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = fill(&state, &template, &download).await {
            tracing::warn!(
                node = %template.node,
                "Hytale Auth: could not cache Hytale {} ({}): {err:#}",
                download.version,
                download.patchline
            );
        }
    });
}

async fn fill(
    state: &State,
    template: &Template,
    download: &GameDownload,
) -> Result<(), anyhow::Error> {
    let db = &state.database;
    let cache_server = ensure_cache_server(state, template).await?;
    let Some(claim) = claim(db, template.node, download).await? else {
        return Ok(());
    };
    tracing::info!(
        node = %template.node,
        "Hytale Auth: caching Hytale {} ({}) on the node",
        download.version,
        download.patchline
    );
    let node = Node::by_uuid(db, template.node).await?;
    let result = match node.api_client(db).await {
        Ok(client) => store(&client, cache_server, download).await,
        Err(err) => Err(err),
    };
    match result {
        Ok(size) => {
            sqlx::query(
                "UPDATE dev_caloptreyx_hytaleauth_cache_builds
                 SET state = 'ready', size = $4, filled = now(), verified = now(), error = NULL
                 WHERE node_uuid = $1 AND patchline = $2 AND started = $3",
            )
            .bind(template.node)
            .bind(&download.patchline)
            .bind(claim)
            .bind(size)
            .execute(db.write())
            .await?;
            tracing::info!(
                node = %template.node,
                "Hytale Auth: cached Hytale {} ({}) on the node",
                download.version,
                download.patchline
            );
        }
        Err(err) => {
            sqlx::query(
                "UPDATE dev_caloptreyx_hytaleauth_cache_builds SET state = 'failed', error = $4
                 WHERE node_uuid = $1 AND patchline = $2 AND started = $3",
            )
            .bind(template.node)
            .bind(&download.patchline)
            .bind(claim)
            .bind(format!("{err:#}"))
            .execute(db.write())
            .await?;
            return Err(err);
        }
    }
    Ok(())
}

/// Takes the fill of a node's patchline over, unless another fill of it is running or the same
/// build failed a moment ago (the conditions of [`action`]). Returns the claim: the fill's start
/// time, which its result must match to be recorded.
async fn claim(
    db: &Database,
    node: Uuid,
    download: &GameDownload,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO dev_caloptreyx_hytaleauth_cache_builds AS b
             (node_uuid, patchline, version, sha256, state, started)
         VALUES ($1, $2, $3, $4, 'filling', now())
         ON CONFLICT (node_uuid, patchline) DO UPDATE
         SET version = EXCLUDED.version, sha256 = EXCLUDED.sha256, size = NULL,
             state = 'filling', error = NULL, started = now(), filled = NULL, verified = NULL
         WHERE (b.state = 'ready' AND (b.version, b.sha256) <> (EXCLUDED.version, EXCLUDED.sha256))
            OR (b.state = 'filling' AND b.started < now() - interval '1 hour')
            OR (b.state = 'failed' AND ((b.version, b.sha256) <> (EXCLUDED.version, EXCLUDED.sha256)
                                        OR b.started < now() - interval '1 hour'))
         RETURNING started",
    )
    .bind(node)
    .bind(&download.patchline)
    .bind(&download.version)
    .bind(&download.sha256)
    .fetch_optional(db.write())
    .await
}

/// Has Wings fetch the build into the cache server, checks it and drops the patchline's other
/// builds. Returns the zip's size.
async fn store(
    client: &WingsClient,
    cache_server: Uuid,
    download: &GameDownload,
) -> Result<i64, anyhow::Error> {
    let directory = download.patchline.as_str();
    let file_name = format!("{}.zip", download.version);
    let path = build_path(&download.patchline, &download.version);
    let request = wings_api::servers_server_files_pull::post::RequestBody {
        root: directory.into(),
        url: download.url.expose().into(),
        file_name: Some(file_name.as_str().into()),
        use_header: false,
        foreground: false,
    };
    let mut attempt = 1;
    loop {
        match client
            .post_servers_server_files_pull(cache_server, &request)
            .await
        {
            Ok(_) => break,
            // a cache server created a moment ago
            Err(ApiHttpError::Http(status, _))
                if status == reqwest::StatusCode::NOT_FOUND && attempt < NEW_SERVER_ATTEMPTS =>
            {
                attempt += 1;
                tokio::time::sleep(NEW_SERVER_WAIT).await;
            }
            Err(ApiHttpError::Http(status, err)) => {
                anyhow::bail!("Wings refused the download ({status}): {}", err.error)
            }
            Err(err) => return Err(err.into()),
        }
    }

    // Wings writes to a staging file and moves it into place once complete
    let started = Utc::now();
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        let pulls = client.get_servers_server_files_pull(cache_server).await?;
        let running = pulls.downloads.iter().any(|pull| {
            pull.destination
                .trim_start_matches('/')
                .ends_with(path.as_str())
        });
        if !running {
            break;
        }
        if Utc::now() - started > FILL_STALE {
            anyhow::bail!("the download did not finish within an hour");
        }
    }

    let Some(size) = file_size(client, cache_server, directory, &file_name).await? else {
        anyhow::bail!("the download failed on the node");
    };
    if !matches_checksum(client, cache_server, &path, &download.sha256).await? {
        delete(
            client,
            cache_server,
            directory,
            vec![file_name.as_str().into()],
        )
        .await?;
        anyhow::bail!("the downloaded zip does not match Hytale's checksum");
    }

    // one build per patchline: the others are older
    let others: Vec<CompactString> = list(client, cache_server, directory)
        .await?
        .into_iter()
        .filter(|entry| entry.name != file_name.as_str())
        .map(|entry| entry.name)
        .collect();
    if !others.is_empty() {
        delete(client, cache_server, directory, others).await?;
    }
    Ok(size)
}

async fn list(
    client: &WingsClient,
    cache_server: Uuid,
    directory: &str,
) -> Result<Vec<wings_api::DirectoryEntry>, ApiHttpError> {
    let query = wings_api::servers_server_files_list::get::Query {
        directory: Some(directory.into()),
        per_page: Some(100),
        page: Some(1),
        ..Default::default()
    };
    match client
        .get_servers_server_files_list(cache_server, &query)
        .await
    {
        Ok(response) => Ok(response.entries),
        Err(ApiHttpError::Http(status, _)) if status == reqwest::StatusCode::NOT_FOUND => {
            Ok(Vec::new())
        }
        Err(err) => Err(err),
    }
}

async fn file_size(
    client: &WingsClient,
    cache_server: Uuid,
    directory: &str,
    file_name: &str,
) -> Result<Option<i64>, ApiHttpError> {
    Ok(list(client, cache_server, directory)
        .await?
        .into_iter()
        .find(|entry| entry.file && entry.name == file_name)
        .map(|entry| entry.size as i64))
}

/// Whether the cached file's SHA-256 is `sha256`. A missing file does not match.
async fn matches_checksum(
    client: &WingsClient,
    cache_server: Uuid,
    path: &str,
    sha256: &str,
) -> Result<bool, ApiHttpError> {
    let query = wings_api::servers_server_files_fingerprints::get::Query {
        algorithm: Some(wings_api::Algorithm::Sha256),
        files: Some(vec![path.into()]),
        ..Default::default()
    };
    match client
        .get_servers_server_files_fingerprints(cache_server, &query)
        .await
    {
        Ok(response) => Ok(response
            .fingerprints
            .values()
            .next()
            .is_some_and(|hash| hash.eq_ignore_ascii_case(sha256))),
        Err(ApiHttpError::Http(status, _))
            if status == reqwest::StatusCode::NOT_FOUND
                || status == reqwest::StatusCode::EXPECTATION_FAILED =>
        {
            Ok(false)
        }
        Err(err) => Err(err),
    }
}

async fn delete(
    client: &WingsClient,
    cache_server: Uuid,
    directory: &str,
    files: Vec<CompactString>,
) -> Result<(), ApiHttpError> {
    client
        .post_servers_server_files_delete(
            cache_server,
            &wings_api::servers_server_files_delete::post::RequestBody {
                root: directory.into(),
                files,
            },
        )
        .await?;
    Ok(())
}

/// The node's cache server, created if it has none yet.
async fn ensure_cache_server(state: &State, template: &Template) -> Result<Uuid, anyhow::Error> {
    let _guard = CREATE_LOCK.lock().await;
    let db = &state.database;
    if let Some(server) = cache_server_of(db, template.node).await? {
        return Ok(server);
    }
    // an admin owns it: the files of a server are open to its owner
    let owner: Option<Uuid> =
        sqlx::query_scalar("SELECT uuid FROM users WHERE admin ORDER BY created LIMIT 1")
            .fetch_optional(db.read())
            .await?;
    let owner = owner.ok_or_else(|| anyhow::anyhow!("no admin user can own a cache server"))?;
    let server = Server::create(
        state,
        CreateServerOptions {
            node_uuid: template.node,
            owner_uuid: owner,
            egg_uuid: template.egg,
            backup_configuration_uuid: None,
            allocation_uuid: None,
            allocation_uuids: Vec::new(),
            start_on_completion: false,
            skip_installer: true,
            external_id: None,
            name: "Hytale build cache".into(),
            description: Some(
                "The Hytale Auth extension keeps this node's Hytale server builds here, so \
                 Hytale servers install new versions from the node. Managed by the extension: \
                 it is never started. Deleting it clears the node's cache."
                    .into(),
            ),
            limits: AdminApiServerLimits {
                cpu: 0,
                memory: 0,
                memory_overhead: 0,
                swap: 0,
                disk: 0,
                io_weight: None,
                bandwidth: None,
            },
            pinned_cpus: Vec::new(),
            startup:
                "echo 'The Hytale build cache of the Hytale Auth extension is not a game server.'"
                    .into(),
            image: template.image.clone(),
            labels: IndexMap::from([(
                CompactString::from(LABEL),
                CompactString::from(LABEL_VALUE),
            )]),
            timezone: None,
            trash: None,
            hugepages_passthrough_enabled: false,
            kvm_passthrough_enabled: false,
            // extensions may add fields to these limits: built from JSON, they start empty
            feature_limits: serde_json::from_value::<ApiServerFeatureLimits>(serde_json::json!({
                "allocations": 0,
                "databases": 0,
                "backups": 0,
                "schedules": 0,
            }))?,
            variables: HashMap::new(),
        },
    )
    .await?;
    let uuid = server.uuid;
    let recorded = sqlx::query(
        "INSERT INTO dev_caloptreyx_hytaleauth_cache_servers (node_uuid, server_uuid)
         VALUES ($1, $2)",
    )
    .bind(template.node)
    .bind(uuid)
    .execute(db.write())
    .await;
    if let Err(err) = recorded {
        if let Err(delete_err) = server
            .delete(state, DeleteServerOptions { force: true })
            .await
        {
            tracing::warn!(server = %uuid, "Hytale Auth: could not delete an unused cache server: {delete_err:#}");
        }
        return Err(err.into());
    }
    tracing::info!(server = %uuid, node = %template.node, "Hytale Auth: created the node's build cache server");

    // suspended, so nobody starts it by mistake; Wings keeps serving its files to the panel
    let mut server = server;
    server
        .update(
            state,
            UpdateServerOptions {
                suspended: Some(true),
                ..Default::default()
            },
        )
        .await?;
    match Server::by_uuid(db, uuid).await {
        Ok(server) => {
            if let Err(err) = server.sync(state).await {
                tracing::warn!(server = %uuid, "Hytale Auth: could not sync the cache server to Wings: {err:#}");
            }
        }
        Err(err) => {
            tracing::warn!(server = %uuid, "Hytale Auth: could not reload the cache server: {err:#}")
        }
    }
    Ok(uuid)
}

/// A node's cache, as the admin page shows it.
#[derive(Debug, Serialize)]
pub struct NodeCache {
    pub node_uuid: Uuid,
    pub node_name: String,
    pub server_uuid: Uuid,
    pub builds: Vec<Build>,
}

pub async fn overview(db: &Database) -> Result<Vec<NodeCache>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT c.node_uuid, n.name AS node_name, c.server_uuid
         FROM dev_caloptreyx_hytaleauth_cache_servers c
         JOIN nodes n ON n.uuid = c.node_uuid
         ORDER BY n.name",
    )
    .fetch_all(db.read())
    .await?;
    let mut caches = Vec::with_capacity(rows.len());
    for row in rows {
        let node_uuid: Uuid = row.try_get("node_uuid")?;
        let builds = sqlx::query(
            "SELECT patchline, version, sha256, size, state, error, started, filled, verified
             FROM dev_caloptreyx_hytaleauth_cache_builds WHERE node_uuid = $1 ORDER BY patchline",
        )
        .bind(node_uuid)
        .fetch_all(db.read())
        .await?
        .iter()
        .map(build_from_row)
        .collect::<Result<Vec<_>, _>>()?;
        caches.push(NodeCache {
            node_uuid,
            node_name: row.try_get("node_name")?,
            server_uuid: row.try_get("server_uuid")?,
            builds,
        });
    }
    Ok(caches)
}

/// Clears a node's cache: deletes its cache server, files and all. The next start on the node
/// that needs a build creates a new one. `false` when the node has no cache.
pub async fn clear(state: &State, node: Uuid) -> Result<bool, anyhow::Error> {
    let _guard = CREATE_LOCK.lock().await;
    let Some(uuid) = cache_server_of(&state.database, node).await? else {
        return Ok(false);
    };
    match Server::by_uuid_optional(&state.database, uuid).await? {
        Some(server) => {
            server
                .delete(state, DeleteServerOptions { force: false })
                .await?
        }
        // gone already; the row goes with the server, but not if it was removed by hand
        None => {
            sqlx::query("DELETE FROM dev_caloptreyx_hytaleauth_cache_servers WHERE node_uuid = $1")
                .bind(node)
                .execute(state.database.write())
                .await?;
        }
    }
    Ok(true)
}

/// Hashes the cached builds whose last check is a day old again, then waits [`VERIFY_INTERVAL`].
/// A build that no longer matches (or is gone) is dropped, so the next start that needs it
/// fetches it again.
pub async fn verify(state: &State) -> Result<(), anyhow::Error> {
    let db = &state.database;
    let rows = sqlx::query(
        "SELECT b.node_uuid, c.server_uuid, b.patchline, b.version, b.sha256
         FROM dev_caloptreyx_hytaleauth_cache_builds b
         JOIN dev_caloptreyx_hytaleauth_cache_servers c ON c.node_uuid = b.node_uuid
         WHERE b.state = 'ready' AND COALESCE(b.verified, b.filled, b.started) < $1",
    )
    .bind(Utc::now() - VERIFY_AFTER)
    .fetch_all(db.read())
    .await?;
    for row in rows {
        let node: Uuid = row.try_get("node_uuid")?;
        let cache_server: Uuid = row.try_get("server_uuid")?;
        let patchline: String = row.try_get("patchline")?;
        let version: String = row.try_get("version")?;
        let sha256: String = row.try_get("sha256")?;
        if let Err(err) =
            verify_build(state, node, cache_server, &patchline, &version, &sha256).await
        {
            // node offline: checked again within the hour
            tracing::debug!(node = %node, "Hytale Auth: could not check the cached Hytale {version}: {err:#}");
        }
    }
    tokio::time::sleep(VERIFY_INTERVAL).await;
    Ok(())
}

async fn verify_build(
    state: &State,
    node: Uuid,
    cache_server: Uuid,
    patchline: &str,
    version: &str,
    sha256: &str,
) -> Result<(), anyhow::Error> {
    let db = &state.database;
    let client = Node::by_uuid(db, node).await?.api_client(db).await?;
    let path = build_path(patchline, version);
    if matches_checksum(&client, cache_server, &path, sha256).await? {
        sqlx::query(
            "UPDATE dev_caloptreyx_hytaleauth_cache_builds SET verified = now()
             WHERE node_uuid = $1 AND patchline = $2 AND version = $3 AND state = 'ready'",
        )
        .bind(node)
        .bind(patchline)
        .bind(version)
        .execute(db.write())
        .await?;
        return Ok(());
    }
    tracing::warn!(node = %node, "Hytale Auth: the cached Hytale {version} ({patchline}) no longer matches its checksum; dropped");
    sqlx::query(
        "UPDATE dev_caloptreyx_hytaleauth_cache_builds
         SET state = 'failed', error = 'the cached zip no longer matched its checksum',
             started = now() - interval '1 hour'
         WHERE node_uuid = $1 AND patchline = $2 AND version = $3 AND state = 'ready'",
    )
    .bind(node)
    .bind(patchline)
    .bind(version)
    .execute(db.write())
    .await?;
    delete(
        &client,
        cache_server,
        patchline,
        vec![format!("{version}.zip").into()],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(state: &str, version: &str, minutes_ago: i64) -> Build {
        Build {
            patchline: "release".into(),
            version: version.into(),
            sha256: "ab".repeat(32),
            size: None,
            state: state.into(),
            error: None,
            started: Utc::now() - chrono::Duration::minutes(minutes_ago),
            filled: None,
            verified: None,
        }
    }

    #[test]
    fn a_start_uses_only_a_ready_build_with_the_same_version_and_checksum() {
        let now = Utc::now();
        let sha = "ab".repeat(32);
        assert_eq!(action(None, "0.7.7", &sha, now), Action::Fill);
        assert_eq!(
            action(Some(&build(READY, "0.7.7", 600)), "0.7.7", &sha, now),
            Action::Use
        );
        // a new version, or the same version with another checksum, is fetched again
        assert_eq!(
            action(Some(&build(READY, "0.7.6", 600)), "0.7.7", &sha, now),
            Action::Fill
        );
        assert_eq!(
            action(
                Some(&build(READY, "0.7.7", 600)),
                "0.7.7",
                &"cd".repeat(32),
                now
            ),
            Action::Fill
        );
    }

    #[test]
    fn running_and_recently_failed_fills_are_not_repeated() {
        let now = Utc::now();
        let sha = "ab".repeat(32);
        assert_eq!(
            action(Some(&build(FILLING, "0.7.7", 5)), "0.7.7", &sha, now),
            Action::Wait
        );
        // a fill that never finished is taken over
        assert_eq!(
            action(Some(&build(FILLING, "0.7.7", 61)), "0.7.7", &sha, now),
            Action::Fill
        );
        assert_eq!(
            action(Some(&build(FAILED, "0.7.7", 5)), "0.7.7", &sha, now),
            Action::Wait
        );
        assert_eq!(
            action(Some(&build(FAILED, "0.7.7", 61)), "0.7.7", &sha, now),
            Action::Fill
        );
        // a new build does not wait for the old one's failure to age
        assert_eq!(
            action(Some(&build(FAILED, "0.7.6", 5)), "0.7.7", &sha, now),
            Action::Fill
        );
    }

    #[test]
    fn builds_live_in_one_directory_per_patchline() {
        assert_eq!(build_path("release", "0.7.7"), "release/0.7.7.zip");
        assert_eq!(
            build_path("pre-release", "0.8.0-pre.7"),
            "pre-release/0.8.0-pre.7.zip"
        );
    }
}
