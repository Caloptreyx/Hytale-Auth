use shared::{
    State,
    extensions::{
        Extension, ExtensionRouteBuilder, ExtensionUpdateInfo,
        background_tasks::BackgroundTaskBuilder, settings::ExtensionSettingsDeserializer,
    },
};
use std::sync::Arc;

mod hytale;
mod inject;
mod refresh;
mod routes;
mod settings;

pub const PACKAGE: &str = "dev.caloptreyx.hytaleauth";

const LATEST_RELEASE: &str = "https://api.github.com/repos/Caloptreyx/Hytale-Auth/releases/latest";

#[derive(serde::Serialize, serde::Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: String,
}

fn version_from_tag(tag: &str) -> Result<semver::Version, semver::Error> {
    semver::Version::parse(tag.trim_start_matches('v'))
}

#[derive(Default)]
pub struct ExtensionStruct;

#[async_trait::async_trait]
impl Extension for ExtensionStruct {
    async fn initialize(&mut self, _state: State) {
        inject::register();
    }

    async fn initialize_router(
        &mut self,
        state: State,
        builder: ExtensionRouteBuilder,
    ) -> ExtensionRouteBuilder {
        builder.add_admin_api_router(|router| {
            router.nest(&format!("/extensions/{PACKAGE}"), routes::router(&state))
        })
    }

    async fn initialize_background_tasks(
        &mut self,
        _state: State,
        builder: BackgroundTaskBuilder,
    ) -> BackgroundTaskBuilder {
        builder
            .add_task("hytale-auth-refresh", |state| async move {
                refresh::task(&state).await
            })
            .await;
        builder
    }

    async fn settings_deserializer(&self, _state: State) -> ExtensionSettingsDeserializer {
        Arc::new(settings::SettingsDataDeserializer)
    }

    async fn check_for_updates(
        &self,
        state: State,
        current_version: &semver::Version,
    ) -> Result<Option<ExtensionUpdateInfo>, anyhow::Error> {
        let release: Release = state
            .cache
            .cached(
                "dev.caloptreyx.hytaleauth::latest-release",
                60 * 60,
                || async {
                    let response = state.client.get(LATEST_RELEASE).send().await?;
                    Ok::<Release, anyhow::Error>(
                        response.error_for_status()?.json::<Release>().await?,
                    )
                },
            )
            .await?;

        let latest = version_from_tag(&release.tag_name)?;

        Ok((latest > *current_version).then(|| ExtensionUpdateInfo {
            version: latest,
            changes: release
                .body
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(compact_str::CompactString::from)
                .collect(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_from_tag_accepts_prefixed_and_bare_tags() {
        assert_eq!(version_from_tag("v0.2.0").unwrap().to_string(), "0.2.0");
        assert_eq!(version_from_tag("1.0.0").unwrap().to_string(), "1.0.0");
        assert!(version_from_tag("invalid").is_err());
    }
}
