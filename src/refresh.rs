//! Refreshes the stored Hytale OAuth tokens every 30 minutes so servers always receive a valid
//! access token.
use crate::{hytale, settings};
use shared::State;
use std::time::Duration;

const REFRESH_INTERVAL: Duration = Duration::from_secs(30 * 60);

/// Refreshes the linked Hytale OAuth tokens once if a refresh token is configured.
pub async fn refresh_once(state: &State) -> Result<bool, anyhow::Error> {
    let _guard = settings::refresh_lock().lock().await;

    let current = settings::load(state).await?;
    if current.refresh_token.trim().is_empty() {
        return Ok(false);
    }

    let tokens = hytale::refresh_tokens(&state.client, current.refresh_token.trim()).await?;

    let updated = settings::Settings {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        profile_uuid: current.profile_uuid,
    };
    settings::save(state, updated).await?;

    Ok(true)
}

/// Background task loop executed by Calagopus on the primary instance.
pub async fn task(state: &State) -> Result<(), anyhow::Error> {
    match refresh_once(state).await {
        Ok(true) => tracing::info!("Hytale Auth: refreshed Hytale OAuth tokens"),
        Ok(false) => tracing::debug!("Hytale Auth: no refresh token configured, skipping refresh"),
        Err(err) => tracing::warn!("Hytale Auth: could not refresh Hytale tokens: {err:#}"),
    }

    tokio::time::sleep(REFRESH_INTERVAL).await;
    Ok(())
}
