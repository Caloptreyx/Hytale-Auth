//! Hytale OAuth 2.0 device flow, refresh token exchange, and game profile lookup.
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const DEVICE_AUTH_URL: &str = "https://oauth.accounts.hytale.com/oauth2/device/auth";
const TOKEN_URL: &str = "https://oauth.accounts.hytale.com/oauth2/token";
const PROFILES_URL: &str = "https://account-data.hytale.com/my-account/get-profiles";

const CLIENT_ID: &str = "hytale-server";
const SCOPE: &str = "openid offline auth:server";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceAuth {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    #[serde(default = "default_expires_in")]
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
}

fn default_expires_in() -> u64 {
    900
}

fn default_interval() -> u64 {
    5
}

#[derive(Clone, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .finish()
    }
}

#[derive(Debug)]
pub enum DevicePoll {
    Pending { slow_down: bool },
    Expired,
    Denied,
    Authorized(Tokens),
    Failed(String),
}

#[derive(Deserialize)]
struct OAuthErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct ProfilesResponse {
    #[serde(default)]
    profiles: Vec<ProfileEntry>,
}

#[derive(Deserialize)]
struct ProfileEntry {
    uuid: String,
}

/// Starts a Hytale OAuth 2.0 device authorization flow.
pub async fn start_device_auth(client: &reqwest::Client) -> Result<DeviceAuth, anyhow::Error> {
    let response = client
        .post(DEVICE_AUTH_URL)
        .timeout(REQUEST_TIMEOUT)
        .form(&[("client_id", CLIENT_ID), ("scope", SCOPE)])
        .send()
        .await
        .context("could not reach Hytale OAuth endpoint")?;

    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("couldn't start link process (HTTP {status}): {body}");
    }

    serde_json::from_str(&body).context("invalid device authorization response from Hytale")
}

/// Polls the Hytale OAuth token endpoint for a pending device code.
pub async fn poll_device_token(
    client: &reqwest::Client,
    device_code: &str,
) -> Result<DevicePoll, anyhow::Error> {
    let response = client
        .post(TOKEN_URL)
        .timeout(REQUEST_TIMEOUT)
        .form(&[
            ("client_id", CLIENT_ID),
            ("grant_type", DEVICE_GRANT),
            ("device_code", device_code),
        ])
        .send()
        .await
        .context("could not reach Hytale token endpoint")?;

    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    Ok(parse_device_poll_response(status.is_success(), &body))
}

/// Exchanges a refresh token for a fresh access token and refresh token.
pub async fn refresh_tokens(
    client: &reqwest::Client,
    refresh_token: &str,
) -> Result<Tokens, anyhow::Error> {
    let response = client
        .post(TOKEN_URL)
        .timeout(REQUEST_TIMEOUT)
        .form(&[
            ("client_id", CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ])
        .send()
        .await
        .context("could not reach Hytale token endpoint")?;

    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("couldn't request new token (HTTP {status}): {body}");
    }

    parse_tokens_response(&body)
}

/// Fetches the linked account's profiles and returns the first profile UUID, if available.
pub async fn first_profile_uuid(
    client: &reqwest::Client,
    access_token: &str,
) -> Result<Option<String>, anyhow::Error> {
    let response = client
        .get(PROFILES_URL)
        .timeout(REQUEST_TIMEOUT)
        .bearer_auth(access_token)
        .send()
        .await
        .context("could not reach Hytale profiles endpoint")?;

    if !response.status().is_success() {
        return Ok(None);
    }

    let body = response.text().await.unwrap_or_default();
    Ok(parse_first_profile_uuid(&body))
}

fn parse_tokens_response(body: &str) -> Result<Tokens, anyhow::Error> {
    let tokens: Tokens =
        serde_json::from_str(body).context("invalid token response from Hytale")?;
    if tokens.access_token.is_empty() || tokens.refresh_token.is_empty() {
        bail!("Hytale returned empty access or refresh token");
    }
    Ok(tokens)
}

fn parse_device_poll_response(ok: bool, body: &str) -> DevicePoll {
    if ok {
        return match parse_tokens_response(body) {
            Ok(tokens) => DevicePoll::Authorized(tokens),
            Err(err) => DevicePoll::Failed(err.to_string()),
        };
    }

    if let Ok(err) = serde_json::from_str::<OAuthErrorBody>(body) {
        return match err.error.as_str() {
            "authorization_pending" => DevicePoll::Pending { slow_down: false },
            "slow_down" => DevicePoll::Pending { slow_down: true },
            "expired_token" => DevicePoll::Expired,
            "access_denied" => DevicePoll::Denied,
            code if !code.is_empty() => DevicePoll::Failed(
                err.error_description
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| code.to_string()),
            ),
            _ => DevicePoll::Pending { slow_down: false },
        };
    }

    DevicePoll::Pending { slow_down: false }
}

fn parse_first_profile_uuid(body: &str) -> Option<String> {
    let parsed: ProfilesResponse = serde_json::from_str(body).ok()?;
    parsed
        .profiles
        .into_iter()
        .map(|entry| entry.uuid)
        .find(|uuid| !uuid.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_poll_states() {
        assert!(matches!(
            parse_device_poll_response(false, r#"{"error":"authorization_pending"}"#),
            DevicePoll::Pending { slow_down: false }
        ));
        assert!(matches!(
            parse_device_poll_response(false, r#"{"error":"slow_down"}"#),
            DevicePoll::Pending { slow_down: true }
        ));
        assert!(matches!(
            parse_device_poll_response(false, r#"{"error":"expired_token"}"#),
            DevicePoll::Expired
        ));
        assert!(matches!(
            parse_device_poll_response(false, r#"{"error":"access_denied"}"#),
            DevicePoll::Denied
        ));
        match parse_device_poll_response(
            true,
            r#"{"access_token":"eyJ.acc","refresh_token":"ref.tok"}"#,
        ) {
            DevicePoll::Authorized(tokens) => {
                assert_eq!(tokens.access_token, "eyJ.acc");
                assert_eq!(tokens.refresh_token, "ref.tok");
            }
            other => panic!("expected Authorized, got {other:?}"),
        }
    }

    #[test]
    fn extracts_first_profile_uuid() {
        let body = r#"{"profiles":[{"uuid":"11111111-2222-3333-4444-555555555555","username":"Player"},{"uuid":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"}]}"#;
        assert_eq!(
            parse_first_profile_uuid(body).as_deref(),
            Some("11111111-2222-3333-4444-555555555555")
        );
        assert_eq!(parse_first_profile_uuid(r#"{"profiles":[]}"#), None);
    }

    #[test]
    fn rejects_empty_tokens() {
        assert!(parse_tokens_response(r#"{"access_token":"","refresh_token":"r"}"#).is_err());
        assert!(parse_tokens_response(r#"{"access_token":"a","refresh_token":""}"#).is_err());
    }
}
