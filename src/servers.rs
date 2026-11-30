//! Per server: whether it signs in automatically, how its last start went, and the game session
//! the panel minted for it, kept until it is ended (see `sessions`).
use crate::{accounts::Source, hytale::HytaleError};
use chrono::{DateTime, Utc};
use serde::Serialize;
use shared::database::Database;
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct LastStart {
    pub source: Option<Source>,
    pub profile_name: Option<String>,
    /// When the panel minted the game session the server started with.
    pub minted: Option<DateTime<Utc>>,
    pub session_expires: Option<DateTime<Utc>>,
    pub error: Option<String>,
    pub error_message: Option<String>,
    pub error_at: Option<DateTime<Utc>>,
}

/// Automatic login is on unless the server turned it off.
pub async fn automatic(db: &Database, server: Uuid) -> Result<bool, sqlx::Error> {
    let automatic: Option<bool> = sqlx::query_scalar(
        "SELECT automatic FROM dev_caloptreyx_hytaleauth_servers WHERE server_uuid = $1",
    )
    .bind(server)
    .fetch_optional(db.read())
    .await?;
    Ok(automatic.unwrap_or(true))
}

pub async fn set_automatic(
    db: &Database,
    server: Uuid,
    automatic: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO dev_caloptreyx_hytaleauth_servers (server_uuid, automatic) VALUES ($1, $2)
         ON CONFLICT (server_uuid) DO UPDATE SET automatic = EXCLUDED.automatic",
    )
    .bind(server)
    .bind(automatic)
    .execute(db.write())
    .await?;
    Ok(())
}

pub async fn last_start(db: &Database, server: Uuid) -> Result<Option<LastStart>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT source, profile_name, minted, session_expires, error, error_message, error_at
         FROM dev_caloptreyx_hytaleauth_servers
         WHERE server_uuid = $1 AND (minted IS NOT NULL OR error IS NOT NULL)",
    )
    .bind(server)
    .fetch_optional(db.read())
    .await?;
    let Some(row) = row else { return Ok(None) };
    let source: Option<String> = row.try_get("source")?;
    Ok(Some(LastStart {
        source: source.map(|source| {
            if source == "user" {
                Source::User
            } else {
                Source::Host
            }
        }),
        profile_name: row.try_get("profile_name")?,
        minted: row.try_get("minted")?,
        session_expires: row.try_get("session_expires")?,
        error: row.try_get("error")?,
        error_message: row.try_get("error_message")?,
        error_at: row.try_get("error_at")?,
    }))
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::User => "user",
        Source::Host => "host",
    }
}

/// The server started with a game session of `account`. A digest of the session token recognises
/// it in the container's environment later; the token itself is kept encrypted with the panel's
/// key, only to end the session once no run of the server uses it.
#[allow(clippy::too_many_arguments)]
pub async fn record_session(
    db: &Database,
    server: Uuid,
    source: Source,
    account: Uuid,
    profile_name: &str,
    session_digest: &str,
    session_token: &[u8],
    expires: Option<DateTime<Utc>>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO dev_caloptreyx_hytaleauth_servers
             (server_uuid, account_id, source, profile_name, session_digest, session_token, minted,
              session_expires)
         VALUES ($1, $2, $3, $4, $5, $6, now(), $7)
         ON CONFLICT (server_uuid) DO UPDATE SET
             account_id = EXCLUDED.account_id, source = EXCLUDED.source,
             profile_name = EXCLUDED.profile_name, session_digest = EXCLUDED.session_digest,
             session_token = EXCLUDED.session_token, minted = EXCLUDED.minted,
             session_expires = EXCLUDED.session_expires,
             error = NULL, error_message = NULL, error_at = NULL",
    )
    .bind(server)
    .bind(account)
    .bind(source_name(source))
    .bind(profile_name)
    .bind(session_digest)
    .bind(session_token)
    .bind(expires)
    .execute(db.write())
    .await?;
    Ok(())
}

/// A minted game session still to be ended: its encrypted token, and the digest that lets a start
/// hand it out again.
pub struct StoredSession {
    pub token: Vec<u8>,
    pub digest: Option<String>,
}

/// Takes the server's minted session out of the table, so no start hands it out again, when it
/// was minted more than `older_than` ago. The caller ends it (or puts it back).
pub async fn take_session(
    db: &Database,
    server: Uuid,
    older_than: chrono::Duration,
) -> Result<Option<StoredSession>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE dev_caloptreyx_hytaleauth_servers AS s
         SET session_token = NULL, session_digest = NULL
         FROM (
             SELECT server_uuid, session_token, session_digest
             FROM dev_caloptreyx_hytaleauth_servers
             WHERE server_uuid = $1 AND session_token IS NOT NULL
                 AND minted < now() - make_interval(secs => $2)
             FOR UPDATE
         ) AS old
         WHERE s.server_uuid = old.server_uuid
         RETURNING old.session_token, old.session_digest",
    )
    .bind(server)
    .bind(older_than.num_seconds() as f64)
    .fetch_optional(db.write())
    .await?;
    row.map(|row| {
        Ok(StoredSession {
            token: row.try_get("session_token")?,
            digest: row.try_get("session_digest")?,
        })
    })
    .transpose()
}

/// Puts a taken session back, unless a start stored a new one meanwhile. Whether it did.
pub async fn restore_session(
    db: &Database,
    server: Uuid,
    session: &StoredSession,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE dev_caloptreyx_hytaleauth_servers
         SET session_token = $2, session_digest = $3
         WHERE server_uuid = $1 AND session_token IS NULL",
    )
    .bind(server)
    .bind(&session.token)
    .bind(&session.digest)
    .execute(db.write())
    .await?;
    Ok(result.rows_affected() == 1)
}

/// The servers with a minted session that was not ended yet.
pub async fn with_session(db: &Database) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT server_uuid FROM dev_caloptreyx_hytaleauth_servers WHERE session_token IS NOT NULL",
    )
    .fetch_all(db.read())
    .await
}

/// Whether the session the container holds (by digest) is the one the panel minted for this
/// server, with the same account and profile, and has more than `margin` left.
pub async fn reusable(
    db: &Database,
    server: Uuid,
    account: Uuid,
    profile_name: &str,
    session_digest: &str,
    margin: chrono::Duration,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM dev_caloptreyx_hytaleauth_servers
             WHERE server_uuid = $1 AND account_id = $2 AND profile_name = $3
                 AND session_digest = $4 AND error IS NULL
                 AND session_expires > now() + make_interval(secs => $5)
         )",
    )
    .bind(server)
    .bind(account)
    .bind(profile_name)
    .bind(session_digest)
    .bind(margin.num_seconds() as f64)
    .fetch_one(db.read())
    .await
}

/// The server started without a login because minting its session failed.
pub async fn record_error(
    db: &Database,
    server: Uuid,
    source: Source,
    account: Uuid,
    error: &HytaleError,
) {
    let result = sqlx::query(
        "INSERT INTO dev_caloptreyx_hytaleauth_servers
             (server_uuid, account_id, source, error, error_message, error_at)
         VALUES ($1, $2, $3, $4, $5, now())
         ON CONFLICT (server_uuid) DO UPDATE SET
             account_id = EXCLUDED.account_id, source = EXCLUDED.source,
             minted = NULL, session_expires = NULL, session_digest = NULL, session_token = NULL,
             error = EXCLUDED.error, error_message = EXCLUDED.error_message,
             error_at = EXCLUDED.error_at",
    )
    .bind(server)
    .bind(account)
    .bind(source_name(source))
    .bind(error.code())
    .bind(error.message())
    .execute(db.write())
    .await;
    if let Err(err) = result {
        tracing::warn!(server = %server, "could not record a Hytale login error: {err}");
    }
}
