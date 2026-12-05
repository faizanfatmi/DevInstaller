use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::catalog::Recipe;

const CACHE_TIME: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Default)]
pub(super) struct Releases {
    cache: Mutex<BTreeMap<String, (Instant, Release)>>,
}

impl Releases {
    pub fn update(&self, recipe: &Recipe, installed: &str) -> Result<Option<Recipe>> {
        let bundled = super::is_newer(&recipe.offer.version, installed).then(|| recipe.clone());
        if !recipe.track_release {
            return Ok(bundled);
        }
        let (repository, pinned) = recipe
            .url
            .strip_prefix("https://github.com/")
            .and_then(|url| url.split_once("/releases/download/"))
            .context("Release tracking requires a pinned GitHub release URL")?;
        let (tag, filename) = pinned
            .split_once('/')
            .context("Missing GitHub release asset")?;
        let prefix = tag
            .strip_suffix(&recipe.offer.version)
            .context("Recipe version does not match the release tag")?;
        let latest = match self.latest(repository) {
            Ok(release) => release,
            Err(_) if bundled.is_some() => return Ok(bundled),
            Err(error) => return Err(error),
        };
        // The bundled version remains usable if the newest release skipped
        // this architecture or stopped publishing the selected asset.
        Ok(latest_recipe(recipe, repository, prefix, filename, &latest, installed).or(bundled))
    }

    fn latest(&self, repository: &str) -> Result<Release> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| anyhow::anyhow!("Release cache is unavailable"))?;
        if let Some((time, release)) = cache.get(repository)
            && time.elapsed() < CACHE_TIME
        {
            return Ok(release.clone());
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let mut response = agent
            .get(format!(
                "https://api.github.com/repos/{repository}/releases/latest"
            ))
            .header("User-Agent", "DevInstaller")
            .header("Accept", "application/vnd.github+json")
            .call()?;
        let release: Release = serde_json::from_reader(
            response
                .body_mut()
                .with_config()
                .limit(1024 * 1024)
                .reader(),
        )?;
        cache.insert(repository.to_owned(), (Instant::now(), release.clone()));
        Ok(release)
    }
}

fn latest_recipe(
    pinned: &Recipe,
    repository: &str,
    prefix: &str,
    filename: &str,
    latest: &Release,
    installed: &str,
) -> Option<Recipe> {
    let version = latest.tag_name.strip_prefix(prefix)?;
    if !super::is_newer(version, installed) || super::is_newer(&pinned.offer.version, version) {
        return None;
    }
    let url = format!(
        "https://github.com/{repository}/releases/download/{}/{filename}",
        latest.tag_name
    );
    let asset = latest
        .assets
        .iter()
        .find(|asset| asset.name == filename && asset.browser_download_url == url)?;
    let digest = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut recipe = pinned.clone();
    recipe.offer.version = version.to_owned();
    recipe.url = url;
    recipe.sha256 = digest.to_owned();
    Some(recipe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;

    #[test]
    fn release_update_requires_the_expected_asset_and_a_newer_version() {
        let catalog = Catalog::bundled().unwrap();
        let Some(pinned) = catalog.recipes().find(|recipe| recipe.offer.key.id == "jq") else {
            return;
        };
        let filename = pinned.url.rsplit('/').next().unwrap();
        let mut release = Release {
            tag_name: "jq-99.0.0".into(),
            assets: vec![Asset {
                name: filename.into(),
                browser_download_url: format!(
                    "https://github.com/jqlang/jq/releases/download/jq-99.0.0/{filename}"
                ),
                digest: Some(format!("sha256:{}", "a".repeat(64))),
            }],
        };
        assert_eq!(
            latest_recipe(
                pinned,
                "jqlang/jq",
                "jq-",
                filename,
                &release,
                &pinned.offer.version
            )
            .unwrap()
            .offer
            .version,
            "99.0.0"
        );
        assert!(latest_recipe(pinned, "jqlang/jq", "jq-", filename, &release, "99.0.1").is_none());
        release.assets[0].digest = None;
        assert!(
            latest_recipe(
                pinned,
                "jqlang/jq",
                "jq-",
                filename,
                &release,
                &pinned.offer.version
            )
            .is_none()
        );
    }
}
