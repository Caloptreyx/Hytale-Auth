//! Admin API routes mounted at `/api/admin/extensions/dev.caloptreyx.hytaleauth`.
use crate::{
    hytale::{self, DevicePoll},
    settings::{self, Settings},
};
use axum::{
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use shared::{
    GetState, Payload, State,
    models::{admin_activity::GetAdminActivityLogger, user::GetPermissionManager},
    response::{ApiResponse, ApiResponseResult},
};
use utoipa_axum::router::OpenApiRouter;

const READ: &str = "extensions.read";
const MANAGE: &str = "extensions.manage";

#[derive(Serialize)]
struct SettingsResponse {
    access_token: String,
    refresh_token: String,
    profile_uuid: String,
    censored: bool,
}

#[derive(Deserialize)]
struct PollRequest {
    device_code: String,
}

async fn get_settings(state: GetState, permissions: GetPermissionManager) -> ApiResponseResult {
    permissions.has_admin_permission(READ)?;
    let stored = settings::load(&state).await?;
    let can_manage = permissions.has_admin_permission(MANAGE).is_ok();

    let payload = if can_manage {
        SettingsResponse {
            access_token: stored.access_token,
            refresh_token: stored.refresh_token,
            profile_uuid: stored.profile_uuid,
            censored: false,
        }
    } else {
        SettingsResponse {
            access_token: String::new(),
            refresh_token: String::new(),
            profile_uuid: stored.profile_uuid,
            censored: true,
        }
    };

    ApiResponse::new_serialized(json!({ "settings": payload })).ok()
}

async fn put_settings(
    state: GetState,
    permissions: GetPermissionManager,
    activity_logger: GetAdminActivityLogger,
    Payload(data): Payload<Settings>,
) -> ApiResponseResult {
    permissions.has_admin_permission(MANAGE)?;

    let cleaned = data.trimmed();
    if let Err(message) = cleaned.validate() {
        return ApiResponse::error(message)
            .with_status(StatusCode::BAD_REQUEST)
            .ok();
    }

    {
        let _guard = settings::refresh_lock().lock().await;
        settings::save(&state, cleaned.clone()).await?;
    }

    activity_logger
        .log(
            "settings:extensions:update",
            json!({
                "extension": crate::PACKAGE,
                "has_access_token": !cleaned.access_token.is_empty(),
                "has_refresh_token": !cleaned.refresh_token.is_empty(),
                "profile_uuid": cleaned.profile_uuid,
            }),
        )
        .await;

    ApiResponse::new_serialized(json!({
        "settings": SettingsResponse {
            access_token: cleaned.access_token,
            refresh_token: cleaned.refresh_token,
            profile_uuid: cleaned.profile_uuid,
            censored: false,
        }
    }))
    .ok()
}

async fn start_link(state: GetState, permissions: GetPermissionManager) -> ApiResponseResult {
    permissions.has_admin_permission(MANAGE)?;

    let auth = match hytale::start_device_auth(&state.client).await {
        Ok(auth) => auth,
        Err(err) => {
            return ApiResponse::error(err.to_string())
                .with_status(StatusCode::BAD_GATEWAY)
                .ok();
        }
    };

    ApiResponse::new_serialized(auth).ok()
}

async fn poll_link(
    state: GetState,
    permissions: GetPermissionManager,
    activity_logger: GetAdminActivityLogger,
    Payload(body): Payload<PollRequest>,
) -> ApiResponseResult {
    permissions.has_admin_permission(MANAGE)?;

    let device_code = body.device_code.trim();
    if device_code.is_empty() {
        return ApiResponse::error("device_code is required")
            .with_status(StatusCode::BAD_REQUEST)
            .ok();
    }

    let result = match hytale::poll_device_token(&state.client, device_code).await {
        Ok(result) => result,
        Err(err) => {
            return ApiResponse::error(err.to_string())
                .with_status(StatusCode::BAD_GATEWAY)
                .ok();
        }
    };

    match result {
        DevicePoll::Pending { slow_down } => ApiResponse::new_serialized(json!({
            "status": "pending",
            "slow_down": slow_down,
        }))
        .ok(),
        DevicePoll::Expired => ApiResponse::new_serialized(json!({ "status": "expired" })).ok(),
        DevicePoll::Denied => ApiResponse::new_serialized(json!({ "status": "denied" })).ok(),
        DevicePoll::Failed(message) => ApiResponse::new_serialized(json!({
            "status": "failed",
            "message": message,
        }))
        .ok(),
        DevicePoll::Authorized(tokens) => {
            let profile_uuid = hytale::first_profile_uuid(&state.client, &tokens.access_token)
                .await
                .unwrap_or(None)
                .unwrap_or_default();

            let next = {
                let _guard = settings::refresh_lock().lock().await;
                let existing = settings::load(&state).await.unwrap_or_default();
                let merged = Settings {
                    access_token: tokens.access_token,
                    refresh_token: tokens.refresh_token,
                    profile_uuid: if profile_uuid.is_empty() {
                        existing.profile_uuid
                    } else {
                        profile_uuid
                    },
                };
                settings::save(&state, merged.clone()).await?;
                merged
            };

            activity_logger
                .log(
                    "extensions:hytale-auth:link",
                    json!({
                        "extension": crate::PACKAGE,
                        "profile_uuid": next.profile_uuid,
                    }),
                )
                .await;

            ApiResponse::new_serialized(json!({
                "status": "linked",
                "settings": SettingsResponse {
                    access_token: next.access_token,
                    refresh_token: next.refresh_token,
                    profile_uuid: next.profile_uuid,
                    censored: false,
                }
            }))
            .ok()
        }
    }
}

pub fn router(state: &State) -> OpenApiRouter<State> {
    OpenApiRouter::new()
        .route("/settings", get(get_settings).put(put_settings))
        .route("/link", post(start_link))
        .route("/link/poll", post(poll_link))
        .with_state(state.clone())
}
