//! Ends the game sessions the panel minted once no run of their server uses them. Hytale's guide
//! says to end a session when the server shuts down (`DELETE /game-session`), but
//! `HytaleServer.jar` does not end a session it got from the environment, and a session lives on
//! for as long as anyone holding a copy of its tokens keeps refreshing it. So the panel ends it:
//!
//! - at the server's next start that mints a new session (the previous run is over);
//! - when the server is deleted;
//! - when the server is found stopped, every [`SWEEP_INTERVAL`].
//!
//! Ended with the token it was minted with, a session is over for every copy of its tokens,
//! including the ones the server got by refreshing it. A running server's session is never ended.
use crate::{hytale, inject, servers};
use shared::{
    State,
    models::{ByUuid, DeletableModel, ListenerPriority, server::Server},
};
use std::time::Duration;
use uuid::Uuid;

pub const SWEEP_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Ends a session, given its encrypted token. Failures are logged: an unended session expires
/// within the hour unless someone keeps refreshing it.
pub async fn end(state: &State, server: Uuid, encrypted: Vec<u8>) {
    let token = match state.database.decrypt(encrypted).await {
        Ok(token) => hytale::Secret::new(token.to_string()),
        Err(err) => {
            tracing::warn!(server = %server, "Hytale Auth: could not read a game session to end: {err:#}");
            return;
        }
    };
    match hytale::end_game_session(&state.client, &token).await {
        Ok(()) => tracing::debug!(server = %server, "Hytale Auth: ended a game session"),
        Err(err) => {
            tracing::warn!(server = %server, "Hytale Auth: could not end a game session: {err}")
        }
    }
}

/// [`end`] without waiting for it: a start or a deletion is not held up by Hytale.
pub fn end_later(state: &State, server: Uuid, encrypted: Vec<u8>) {
    let state = state.clone();
    tokio::spawn(async move { end(&state, server, encrypted).await });
}

/// Ends the session of a server that is being deleted.
pub fn register() {
    Server::register_delete_handler(ListenerPriority::Normal, |server, _options, state, _tx| {
        Box::pin(async move {
            // never fails the deletion
            match servers::take_session(&state.database, server.uuid, chrono::Duration::zero())
                .await
            {
                Ok(Some(session)) => end_later(state, server.uuid, session.token),
                Ok(None) => {}
                Err(err) => tracing::warn!(
                    server = %server.uuid,
                    "Hytale Auth: could not end the game session of a deleted server: {err}"
                ),
            }
            Ok(())
        })
    });
}

/// Ends the sessions of stopped servers, then waits [`SWEEP_INTERVAL`].
pub async fn sweep(state: &State) -> Result<(), anyhow::Error> {
    for server in servers::with_session(&state.database).await? {
        if let Err(err) = sweep_server(state, server).await {
            tracing::debug!(server = %server, "Hytale Auth: could not check a game session: {err:#}");
        }
    }
    tokio::time::sleep(SWEEP_INTERVAL).await;
    Ok(())
}

async fn sweep_server(state: &State, uuid: Uuid) -> Result<(), anyhow::Error> {
    let Some(server) = Server::by_uuid_optional(&state.database, uuid).await? else {
        return Ok(());
    };
    // Wings unreachable: the server may be running, so the session stays
    if inject::power_state(state, &server).await? != "offline" {
        return Ok(());
    }
    let Some(session) =
        servers::take_session(&state.database, uuid, chrono::Duration::zero()).await?
    else {
        return Ok(());
    };
    // A start that began since may already have handed this session out again: then it goes back.
    // A start that minted a new one leaves it ended.
    let offline = inject::power_state(state, &server)
        .await
        .is_ok_and(|power| power == "offline");
    if !offline && servers::restore_session(&state.database, uuid, &session).await? {
        return Ok(());
    }
    end(state, uuid, session.token).await;
    Ok(())
}
