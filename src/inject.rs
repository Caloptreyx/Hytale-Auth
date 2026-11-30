//! Injects `HYTALE_TOKEN` and `HYTALE_PROFILE` into servers whose egg includes the `hytale`
//! feature, for the entrypoint of the bundled image (`docker/entrypoint.sh`).
use crate::settings;
use compact_str::CompactString;
use indexmap::IndexMap;
use shared::models::server::RemoteApiServer;

pub const EGG_FEATURE: &str = "hytale";
pub const TOKEN_ENV: &str = "HYTALE_TOKEN";
pub const PROFILE_ENV: &str = "HYTALE_PROFILE";

struct InjectedCredentials {
    access_token: String,
    profile_uuid: String,
}

pub fn has_hytale_feature(features: &[CompactString]) -> bool {
    features.iter().any(|feature| feature == EGG_FEATURE)
}

fn apply_credentials(
    environment: &mut IndexMap<CompactString, serde_json::Value>,
    credentials: Option<InjectedCredentials>,
) {
    let Some(credentials) = credentials else {
        return;
    };

    environment.insert(
        TOKEN_ENV.into(),
        serde_json::Value::String(credentials.access_token),
    );
    environment.insert(
        PROFILE_ENV.into(),
        serde_json::Value::String(credentials.profile_uuid),
    );
}

pub fn register() {
    RemoteApiServer::mutate(
        |server, state| {
            Box::pin(async move {
                if !has_hytale_feature(&server.egg.features) {
                    return Ok(None);
                }

                match settings::load(&state).await {
                    Ok(cfg) => Ok(Some(InjectedCredentials {
                        access_token: cfg.access_token,
                        profile_uuid: cfg.profile_uuid,
                    })),
                    Err(err) => {
                        tracing::warn!(
                            server = %server.uuid,
                            "Hytale Auth: failed to load extension settings: {err:#}"
                        );
                        Ok(None)
                    }
                }
            })
        },
        |remote, credentials: Option<InjectedCredentials>, _state| {
            apply_credentials(&mut remote.settings.environment, credentials);
            Ok(())
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_hytale_feature() {
        assert!(has_hytale_feature(&[CompactString::from("hytale")]));
        assert!(has_hytale_feature(&[
            CompactString::from("java_version"),
            CompactString::from("hytale")
        ]));
        assert!(!has_hytale_feature(&[]));
        assert!(!has_hytale_feature(&[CompactString::from("hytale-other")]));
    }

    #[test]
    fn injects_env_vars_only_when_credentials_present() {
        let mut env = IndexMap::new();
        env.insert(CompactString::from("BRANCH"), serde_json::json!("release"));

        apply_credentials(&mut env, None);
        assert_eq!(env.len(), 1);
        assert!(!env.contains_key(TOKEN_ENV));
        assert!(!env.contains_key(PROFILE_ENV));

        apply_credentials(
            &mut env,
            Some(InjectedCredentials {
                access_token: "acc-123".into(),
                profile_uuid: "11111111-2222-3333-4444-555555555555".into(),
            }),
        );
        assert_eq!(env[TOKEN_ENV], "acc-123");
        assert_eq!(env[PROFILE_ENV], "11111111-2222-3333-4444-555555555555");
        assert_eq!(env["BRANCH"], "release");
    }

    #[test]
    fn bundled_json_egg_parses_and_has_hytale_feature() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("egg/hytale-egg.json");
        if !path.exists() {
            return;
        }
        let raw = std::fs::read_to_string(&path).expect("read egg/hytale-egg.json");
        let egg: shared::models::nest_egg::ExportedNestEgg =
            serde_json::from_str(&raw).expect("parse egg/hytale-egg.json as ExportedNestEgg");
        assert!(has_hytale_feature(&egg.features));
        assert_eq!(egg.variables.len(), 3);
    }
}
