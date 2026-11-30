//! Encrypted extension settings holding the Hytale OAuth credentials and game profile UUID.
use serde::{Deserialize, Serialize};
use shared::{
    State,
    extensions::settings::{
        ExtensionSettings, SettingsDeserializeExt, SettingsDeserializer, SettingsSerializeExt,
        SettingsSerializer,
    },
};
use std::{fmt, sync::LazyLock};
use tokio::sync::Mutex;

const MAX_ACCESS_TOKEN_LEN: usize = 4096;
const MAX_REFRESH_TOKEN_LEN: usize = 2048;

/// Serializes token refreshes and link completions so two rotations never race on the same
/// single-use Hytale refresh token.
static REFRESH_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

pub fn refresh_lock() -> &'static Mutex<()> {
    &REFRESH_LOCK
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub profile_uuid: String,
}

impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Settings")
            .field(
                "access_token",
                if self.access_token.is_empty() {
                    &"<empty>"
                } else {
                    &"<redacted>"
                },
            )
            .field(
                "refresh_token",
                if self.refresh_token.is_empty() {
                    &"<empty>"
                } else {
                    &"<redacted>"
                },
            )
            .field("profile_uuid", &self.profile_uuid)
            .finish()
    }
}

impl Settings {
    pub fn trimmed(self) -> Self {
        Self {
            access_token: self.access_token.trim().to_string(),
            refresh_token: self.refresh_token.trim().to_string(),
            profile_uuid: self.profile_uuid.trim().to_string(),
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.access_token.len() > MAX_ACCESS_TOKEN_LEN {
            return Err("Hytale Access Token is too long.");
        }
        if self.refresh_token.len() > MAX_REFRESH_TOKEN_LEN {
            return Err("Hytale Refresh Token is too long.");
        }
        if !self.profile_uuid.is_empty() && uuid::Uuid::parse_str(&self.profile_uuid).is_err() {
            return Err("Hytale Profile UUID must be a valid UUID.");
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl SettingsSerializeExt for Settings {
    async fn serialize(
        &self,
        serializer: SettingsSerializer,
    ) -> Result<SettingsSerializer, anyhow::Error> {
        let serializer = serializer
            .write_serde_encrypted_setting("access_token", &self.access_token)
            .await?
            .write_serde_encrypted_setting("refresh_token", &self.refresh_token)
            .await?
            .write_serde_setting("profile_uuid", &self.profile_uuid)?;
        Ok(serializer)
    }
}

pub struct SettingsDataDeserializer;

#[async_trait::async_trait]
impl SettingsDeserializeExt for SettingsDataDeserializer {
    async fn deserialize_boxed(
        &self,
        deserializer: SettingsDeserializer<'_>,
    ) -> Result<ExtensionSettings, anyhow::Error> {
        let access_token = deserializer
            .read_serde_encrypted_setting::<String>("access_token")
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let refresh_token = deserializer
            .read_serde_encrypted_setting::<String>("refresh_token")
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let profile_uuid = deserializer
            .read_serde_setting::<String>("profile_uuid")
            .unwrap_or_default();

        Ok(Box::new(Settings {
            access_token,
            refresh_token,
            profile_uuid,
        }))
    }
}

pub async fn load(state: &State) -> Result<Settings, anyhow::Error> {
    let settings = state.settings.get().await?;
    Ok(settings
        .get_extension_settings::<Settings>(crate::PACKAGE)
        .cloned()
        .unwrap_or_default())
}

pub async fn save(state: &State, next: Settings) -> Result<(), anyhow::Error> {
    let mut panel_settings = state.settings.get_mut().await?;
    let stored: &mut Settings = panel_settings.get_mut_extension_settings(crate::PACKAGE)?;
    *stored = next;
    panel_settings.save().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_tokens() {
        let s = Settings {
            access_token: "secret-access".into(),
            refresh_token: "secret-refresh".into(),
            profile_uuid: "01234567-89ab-cdef-0123-456789abcdef".into(),
        };
        let rendered = format!("{s:?}");
        assert!(!rendered.contains("secret-access"));
        assert!(!rendered.contains("secret-refresh"));
        assert!(rendered.contains("01234567-89ab-cdef-0123-456789abcdef"));
    }

    #[test]
    fn validate_checks_uuid_and_allows_empty() {
        assert!(Settings::default().validate().is_ok());

        let valid = Settings {
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            profile_uuid: "01234567-89ab-cdef-0123-456789abcdef".into(),
        };
        assert!(valid.validate().is_ok());

        let invalid = Settings {
            profile_uuid: "not-a-uuid".into(),
            ..Settings::default()
        };
        assert!(invalid.validate().is_err());
    }
}
