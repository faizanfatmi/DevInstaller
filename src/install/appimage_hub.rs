use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use serde::Deserialize;
use ureq::ResponseExt;

use crate::catalog::{Backend, Catalog, Identity, Key, Kind, Offer, Screenshot};

const FEED: &str = "https://appimage.github.io/feed.json";
const ORIGIN: &str = "AppImageHub";
const DATA: &str = "https://raw.githubusercontent.com/AppImage/appimage.github.io/master/data";

#[derive(Default)]
pub(super) struct Hub {
    cache: Mutex<Option<CachedFeed>>,
}

struct CachedFeed {
    expires: Instant,
    entries: Option<Arc<[Entry]>>,
}

#[derive(Deserialize)]
struct Feed {
    items: Vec<Entry>,
}

#[derive(Deserialize)]
pub(super) struct Entry {
    name: String,
    description: Option<String>,
    links: Option<Vec<Link>>,
    icons: Option<Vec<String>>,
    screenshots: Option<Vec<String>>,
    categories: Option<Vec<Option<String>>>,
}

#[derive(Deserialize)]
struct Link {
    #[serde(rename = "type")]
    kind: String,
    url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

pub(super) struct Asset {
    pub url: String,
    pub version: String,
    pub sha256: Option<String>,
}

impl Hub {
    pub fn entries(&self) -> Result<Arc<[Entry]>> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| anyhow::anyhow!("AppImageHub cache is unavailable"))?;
        if let Some(cached) = &*cache
            && Instant::now() < cached.expires
        {
            return cached
                .entries
                .clone()
                .context("Could not reach AppImageHub");
        }
        let loaded = read_url(FEED, 16 * 1024 * 1024)
            .and_then(|text| Ok(serde_json::from_str::<Feed>(&text)?))
            .map(|feed| {
                feed.items
                    .into_iter()
                    .filter(|entry| safe_name(&entry.name))
                    .collect::<Arc<[_]>>()
            });
        let stale = cache.as_ref().and_then(|cached| cached.entries.clone());
        let refresh_after = Duration::from_secs(if loaded.is_ok() { 900 } else { 30 });
        let entries = loaded.or_else(|error| stale.ok_or(error));
        *cache = Some(CachedFeed {
            expires: Instant::now() + refresh_after,
            entries: entries.as_ref().ok().cloned(),
        });
        entries
    }
}

pub(super) fn is_key(key: &Key) -> bool {
    key.backend == Backend::AppImage && key.origin == ORIGIN
}

impl Entry {
    pub fn name(&self) -> &str {
        &self.name
    }

    fn component<'a>(&'a self, catalog: &'a Catalog) -> Option<&'a str> {
        catalog.component_for_appimage(&self.name).or_else(|| {
            self.icons.iter().flatten().find_map(|path| {
                let (_, filename) = path.rsplit_once('/')?;
                let (id, _) = filename.rsplit_once('.')?;
                (safe_name(id)
                    && id.split('.').count() >= 3
                    && id
                        .rsplit('.')
                        .next()
                        .is_some_and(|part| part.eq_ignore_ascii_case(&self.name)))
                .then_some(id)
            })
        })
    }

    pub fn matches(&self, catalog: &Catalog, identity: &Identity) -> bool {
        match identity {
            Identity::Component(id) => self.component(catalog) == Some(id.as_str()),
            Identity::Source(key) => is_key(key) && self.name == key.id,
        }
    }

    pub fn offer(&self, catalog: &Catalog) -> Offer {
        let mut key = Key::new(Backend::AppImage, &self.name);
        key.origin = ORIGIN.to_owned();
        let mut offer = Offer::new(key, self.name.replace('_', " "), "");
        offer.component = self.component(catalog).map(str::to_owned);
        offer.remote_icon = self
            .icons
            .iter()
            .flatten()
            .find_map(|path| artwork_url(path));
        offer.screenshots = self
            .screenshots
            .iter()
            .flatten()
            .filter_map(|path| artwork_url(path))
            .map(|url| Screenshot {
                url,
                caption: String::new(),
            })
            .collect();
        if let Some(description) = &self.description {
            let first = description.split("</p>").next().unwrap_or(description);
            let mut plain = String::new();
            let mut inside_tag = false;
            for ch in first.chars() {
                match ch {
                    '<' => inside_tag = true,
                    '>' => inside_tag = false,
                    _ if !inside_tag => plain.push(ch),
                    _ => {}
                }
            }
            let text =
                quick_xml::escape::unescape(&plain).unwrap_or(std::borrow::Cow::Borrowed(&plain));
            offer.summary = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(240)
                .collect();
        }
        let categories = self
            .categories
            .iter()
            .flatten()
            .filter_map(|category| category.as_deref())
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        crate::providers::classify(&mut offer, &categories);
        if offer.kind == Kind::Package {
            offer.kind = Kind::Desktop;
        }
        offer
    }

    pub fn asset(&self) -> Result<Asset> {
        let download = self
            .links
            .iter()
            .flatten()
            .find(|link| link.kind == "Download");
        let github = self
            .links
            .iter()
            .flatten()
            .find(|link| link.kind == "GitHub");
        if let Some(repo) = github.and_then(|link| repository(&link.url))
            && let Ok(asset) = github_asset(repo)
        {
            return Ok(asset);
        }
        if let Some(link) = download
            && let Some(url) = direct_appimage(&link.url)
            && let Ok(asset) = direct_asset(url)
        {
            return Ok(asset);
        }
        let source = read_url(&format!("{DATA}/{}", self.name), 8192)?;
        let source = source.lines().next().unwrap_or_default().trim();
        if let Some(url) = direct_appimage(source) {
            return direct_asset(url);
        }
        if let Some(repo) = repository(source) {
            return github_asset(repo);
        }
        let directory = source.strip_suffix('/').unwrap_or(source);
        if is_https(directory)
            && let Ok(checksums) = read_url(&format!("{directory}/SHA256SUMS"), 1024 * 1024)
            && let Some(asset) = checksum_asset(directory, &checksums, None)
        {
            return Ok(asset);
        }
        anyhow::bail!("AppImageHub has no compatible downloadable AppImage for this catalog entry")
    }
}

fn artwork_url(path: &str) -> Option<String> {
    if path.starts_with("https://appimage.github.io/database/") {
        return Some(path.to_owned());
    }
    path.split('/')
        .all(safe_name)
        .then(|| format!("https://appimage.github.io/database/{path}"))
}

pub(super) fn read_url(url: &str, limit: u64) -> Result<String> {
    let mut response = metadata_agent()
        .get(url)
        .header("User-Agent", "DevInstaller")
        .call()?;
    Ok(response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_string()?)
}

fn metadata_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .into()
}

fn safe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 120
        && !value.starts_with(['.', '-'])
        && value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"._-+".contains(&ch))
}

fn is_https(url: &str) -> bool {
    url.parse::<ureq::http::Uri>()
        .is_ok_and(|uri| uri.scheme_str() == Some("https") && uri.host().is_some())
}

fn repository(url: &str) -> Option<&str> {
    let repo = url
        .strip_prefix("https://github.com/")
        .unwrap_or(url)
        .trim_end_matches('/');
    let mut parts = repo.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    (safe_name(owner) && safe_name(name)).then(|| &repo[..owner.len() + 1 + name.len()])
}

fn compatible_name(filename: &str) -> bool {
    if !safe_name(filename) {
        return false;
    }
    let name = filename.to_ascii_lowercase();
    let Some(stem) = name.strip_suffix(".appimage") else {
        return false;
    };
    let platform = [
        ("x86_64", &["x86_64", "x86-64", "amd64", "x64"][..]),
        ("aarch64", &["aarch64", "arm64"][..]),
        ("x86", &["i686", "i386", "i586", "x86"][..]),
        ("arm", &["armhf", "armv7", "armv7l"][..]),
        ("riscv64", &["riscv64"][..]),
    ];
    platform
        .iter()
        .find(|(_, aliases)| {
            aliases.iter().any(|alias| {
                stem.match_indices(alias).any(|(offset, _)| {
                    let before = stem[..offset].bytes().last();
                    let after = stem[offset + alias.len()..].bytes().next();
                    before.is_none_or(|ch| !ch.is_ascii_alphanumeric())
                        && after.is_none_or(|ch| !ch.is_ascii_alphanumeric())
                })
            })
        })
        .is_none_or(|(architecture, _)| *architecture == std::env::consts::ARCH)
}

fn direct_appimage(url: &str) -> Option<&str> {
    let (_, filename) = url.rsplit_once('/')?;
    (is_https(url) && safe_name(filename) && filename.to_ascii_lowercase().ends_with(".appimage"))
        .then_some(url)
}

fn github_asset(repo: &str) -> Result<Asset> {
    github_api_asset(repo).or_else(|_| github_page_asset(repo))
}

fn github_api_asset(repo: &str) -> Result<Asset> {
    let json = read_url(
        &format!("https://api.github.com/repos/{repo}/releases/latest"),
        2 * 1024 * 1024,
    )?;
    let release: Release = serde_json::from_str(&json)?;
    let prefix = format!("https://github.com/{repo}/releases/download/");
    let package = release
        .assets
        .into_iter()
        .find(|asset| {
            compatible_name(&asset.name)
                && asset.browser_download_url.starts_with(&prefix)
                && asset.browser_download_url.rsplit('/').next() == Some(&asset.name)
        })
        .context("The latest release has no compatible AppImage asset")?;
    Ok(Asset {
        url: package.browser_download_url,
        version: release.tag_name.trim_start_matches('v').to_owned(),
        sha256: package
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .filter(|digest| valid_digest(digest))
            .map(str::to_owned),
    })
}

fn github_page_asset(repo: &str) -> Result<Asset> {
    let response = metadata_agent()
        .head(format!("https://github.com/{repo}/releases/latest"))
        .header("User-Agent", "DevInstaller")
        .call()?;
    let uri = response.get_uri();
    let prefix = format!("/{repo}/releases/tag/");
    let tag = uri
        .path()
        .strip_prefix(&prefix)
        .filter(|tag| uri.host() == Some("github.com") && safe_name(tag))
        .context("Could not identify the latest GitHub release")?;
    let assets = read_url(
        &format!("https://github.com/{repo}/releases/expanded_assets/{tag}"),
        2 * 1024 * 1024,
    )?;
    github_asset_from_page(repo, tag, &assets)
        .context("The latest release has no compatible AppImage asset")
}

fn github_asset_from_page(repo: &str, tag: &str, assets: &str) -> Option<Asset> {
    let prefix = format!("/{repo}/releases/download/{tag}/");
    let path = assets
        .split("href=\"")
        .skip(1)
        .filter_map(|link| link.split_once('"').map(|(path, _)| path))
        .find(|path| path.strip_prefix(&prefix).is_some_and(compatible_name))?;
    Some(Asset {
        url: format!("https://github.com{path}"),
        version: tag.trim_start_matches('v').to_owned(),
        sha256: None,
    })
}

fn version(filename: &str) -> &str {
    filename
        .trim_end_matches(".AppImage")
        .split('-')
        .find(|part| version_numbers(part).is_some())
        .unwrap_or("")
}

fn version_numbers(version: &str) -> Option<Vec<u32>> {
    version.contains('.').then_some(())?;
    version.split('.').map(|part| part.parse().ok()).collect()
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|ch| ch.is_ascii_hexdigit())
}

fn checksum_asset(directory: &str, checksums: &str, prefix: Option<&str>) -> Option<Asset> {
    checksums
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let digest = fields.next()?;
            let filename = fields.next()?.trim_start_matches('*');
            if !valid_digest(digest)
                || !compatible_name(filename)
                || prefix.is_some_and(|prefix| !filename.starts_with(prefix))
            {
                return None;
            }
            let version = version(filename);
            Some((
                version_numbers(version),
                Asset {
                    url: format!("{directory}/{filename}"),
                    version: version.to_owned(),
                    sha256: Some(digest.to_owned()),
                },
            ))
        })
        .max_by(|(left, _), (right, _)| left.cmp(right))
        .map(|(_, asset)| asset)
}

fn direct_asset(url: &str) -> Result<Asset> {
    let (dir, filename) = url.rsplit_once('/').expect("a direct asset has a filename");
    let version = version(filename);
    if !version.is_empty()
        && let Some((prefix, _)) = filename.split_once(version)
    {
        let current = latest_publisher_series(dir);
        for directory in current.as_deref().into_iter().chain([dir]) {
            if let Ok(checksums) = read_url(&format!("{directory}/SHA256SUMS"), 1024 * 1024)
                && let Some(asset) = checksum_asset(directory, &checksums, Some(prefix))
            {
                return Ok(asset);
            }
        }
    }
    anyhow::ensure!(
        compatible_name(filename),
        "This AppImage is published for another architecture"
    );
    match metadata_agent()
        .head(url)
        .header("User-Agent", "DevInstaller")
        .call()
    {
        Ok(_) | Err(ureq::Error::StatusCode(405 | 501)) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(Asset {
        url: url.to_owned(),
        version: version.to_owned(),
        sha256: None,
    })
}

fn latest_publisher_series(dir: &str) -> Option<String> {
    // Some Hub listings pin an older asset in a versioned publisher archive.
    let (parent, platform) = dir.rsplit_once('/')?;
    if platform != "linux" {
        return None;
    }
    let (root, series) = parent.rsplit_once('/')?;
    let version = version_numbers(series.strip_prefix('v')?)?;
    let index = read_url(&format!("{root}/"), 1024 * 1024).ok()?;
    let (_, latest) = index
        .split("href=\"")
        .skip(1)
        .filter_map(|link| {
            let (name, _) = link.split_once('"')?;
            let name = name.strip_suffix('/')?;
            let numbers = version_numbers(name.strip_prefix('v')?)?;
            (numbers.first() == version.first() && numbers > version).then_some((numbers, name))
        })
        .max_by(|(left, _), (right, _)| left.cmp(right))?;
    Some(format!("{root}/{latest}/{platform}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_feed_entries_with_canonical_ids_without_merging_name_variants() {
        let catalog = Catalog;
        let feed: Feed = serde_json::from_str(
            r#"{"items":[
                {
                    "name":"VLC","links":null,"categories":[null,"AudioVideo"],
                    "description":"<p>Media player</p>",
                    "icons":["VLC/icons/128x128/vlc.png"],
                    "screenshots":["VLC/screenshot.png"]
                },
                {"name":"vlcmediaplayerv2"}
            ]}"#,
        )
        .unwrap();
        let id = Identity::Component("org.videolan.VLC".into());
        assert!(feed.items[0].matches(&catalog, &id));
        let offer = feed.items[0].offer(&catalog);
        assert_eq!(offer.summary, "Media player");
        assert_eq!(
            offer.remote_icon.as_deref(),
            Some("https://appimage.github.io/database/VLC/icons/128x128/vlc.png")
        );
        assert_eq!(
            offer.screenshots[0].url,
            "https://appimage.github.io/database/VLC/screenshot.png"
        );
        assert!(!feed.items[1].matches(&catalog, &id));
    }

    #[test]
    fn picks_the_latest_compatible_checksum_entry_for_the_same_app() {
        let wrong_arch = if std::env::consts::ARCH == "aarch64" {
            "x86_64"
        } else {
            "aarch64"
        };
        let digest = "a".repeat(64);
        let checksums = format!(
            "{digest}  Example-1.9.AppImage\n{digest}  Example-1.10.AppImage\n{digest}  Example-2.0-{wrong_arch}.AppImage\n{digest}  Another-99.0.AppImage\n"
        );
        let asset = checksum_asset(
            "https://example.org/downloads",
            &checksums,
            Some("Example-"),
        )
        .unwrap();
        assert_eq!(asset.version, "1.10");
        assert_eq!(asset.sha256, Some(digest));
        assert!(asset.url.ends_with("Example-1.10.AppImage"));
    }

    #[test]
    fn release_page_only_uses_assets_from_the_selected_repository_and_tag() {
        let html = r#"
            <a href="/another/app/releases/download/v2.1.0/Example.AppImage">Wrong repository</a>
            <a href="/example/app/releases/download/v2.0.0/Example.AppImage">Wrong release</a>
            <a href="/example/app/releases/download/v2.1.0/Example.AppImage.zsync">Not a payload</a>
            <a href="/example/app/releases/download/v2.1.0/Example.AppImage">AppImage</a>
        "#;
        let asset = github_asset_from_page("example/app", "v2.1.0", html).unwrap();
        assert_eq!(asset.version, "2.1.0");
        assert_eq!(
            asset.url,
            "https://github.com/example/app/releases/download/v2.1.0/Example.AppImage"
        );
    }
}
