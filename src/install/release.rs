use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::catalog::{Backend, Format, Key, Kind, Offer};

use super::appimage_hub::read_url;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Clone)]
pub(super) struct Download {
    pub offer: Offer,
    pub url: String,
    pub sha256: String,
    pub format: Format,
    pub executable: &'static str,
}

#[derive(Clone, Copy)]
pub(super) enum Publisher {
    Jq,
    Neovim,
}

impl Publisher {
    pub const ALL: [Self; 2] = [Self::Jq, Self::Neovim];

    pub fn for_key(key: &Key) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|publisher| publisher.filename().is_some() && publisher.offer("").key == *key)
    }

    fn repo(self) -> &'static str {
        match self {
            Self::Jq => "jqlang/jq",
            Self::Neovim => "neovim/neovim",
        }
    }

    pub fn offer(self, version: &str) -> Offer {
        let (backend, id, name, component, summary) = match self {
            Self::Jq => (
                Backend::Download,
                "jq",
                "jq",
                "org.jqlang.jq",
                "Filter and transform JSON in the terminal",
            ),
            Self::Neovim => (
                Backend::AppImage,
                "neovim",
                "Neovim",
                "io.neovim.nvim",
                "Extensible terminal text editor",
            ),
        };
        let mut offer = Offer::new(Key::new(backend, id), name, version);
        offer.component = Some(component.into());
        offer.kind = Kind::CommandLine;
        offer.summary = summary.into();
        offer
    }

    pub fn filename(self) -> Option<&'static str> {
        match (self, std::env::consts::OS, std::env::consts::ARCH) {
            (Self::Jq, "linux", "x86_64") => Some("jq-linux-amd64"),
            (Self::Jq, "linux", "aarch64") => Some("jq-linux-arm64"),
            (Self::Jq, "macos", "x86_64") => Some("jq-macos-amd64"),
            (Self::Jq, "macos", "aarch64") => Some("jq-macos-arm64"),
            (Self::Jq, "windows", "x86_64") => Some("jq-windows-amd64.exe"),
            (Self::Neovim, "linux", "x86_64") => Some("nvim-linux-x86_64.appimage"),
            (Self::Neovim, "linux", "aarch64") => Some("nvim-linux-arm64.appimage"),
            _ => None,
        }
    }

    fn download(self, release: Release) -> Result<Download> {
        let filename = self
            .filename()
            .context("Unsupported platform or architecture")?;
        let repo = self.repo();
        let prefix = match self {
            Self::Jq => "jq-",
            Self::Neovim => "v",
        };
        let version = release
            .tag_name
            .strip_prefix(prefix)
            .filter(|version| super::is_newer(version, "0"))
            .context("The latest release has an unsupported version tag")?;
        let url = format!(
            "https://github.com/{repo}/releases/download/{}/{filename}",
            release.tag_name
        );
        let asset = release
            .assets
            .into_iter()
            .find(|asset| asset.name == filename && asset.browser_download_url == url)
            .context("The latest release has no compatible download")?;
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .filter(|digest| {
                digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .context("The latest release has no valid SHA-256 digest")?;
        let (format, executable) = match self {
            Self::Jq if cfg!(windows) => (Format::Binary, "jq.exe"),
            Self::Jq => (Format::Binary, "jq"),
            Self::Neovim => (Format::AppImage, "nvim"),
        };
        Ok(Download {
            offer: self.offer(version),
            url,
            sha256: sha256.to_owned(),
            format,
            executable,
        })
    }
}

#[derive(Default)]
pub(super) struct Releases {
    cache: [Mutex<Option<CachedDownload>>; Publisher::ALL.len()],
}

struct CachedDownload {
    expires: Instant,
    result: Result<Download, String>,
}

impl Releases {
    pub fn latest(&self, publisher: Publisher) -> Result<Download> {
        ensure!(
            publisher.filename().is_some(),
            "Unsupported platform or architecture"
        );
        let mut cache = self.cache[publisher as usize]
            .lock()
            .map_err(|_| anyhow::anyhow!("Release cache is unavailable"))?;
        if let Some(cached) = &*cache
            && Instant::now() < cached.expires
        {
            return cached.result.clone().map_err(anyhow::Error::msg);
        }
        let repo = publisher.repo();
        let result = read_url(
            &format!("https://api.github.com/repos/{repo}/releases/latest"),
            2 * 1024 * 1024,
        )
        .and_then(|body| publisher.download(serde_json::from_str(&body)?))
        .map_err(|error| format!("{error:#}"));
        let seconds = if result.is_ok() { 900 } else { 30 };
        *cache = Some(CachedDownload {
            expires: Instant::now() + Duration::from_secs(seconds),
            result: result.clone(),
        });
        result.map_err(anyhow::Error::msg)
    }

    #[cfg(test)]
    pub(super) fn seed(&self, publisher: Publisher, version: &str) {
        let prefix = match publisher {
            Publisher::Jq => "jq-",
            Publisher::Neovim => "v",
        };
        let tag = format!("{prefix}{version}");
        let repo = publisher.repo();
        let filename = publisher.filename().unwrap();
        let download = publisher
            .download(Release {
                assets: vec![Asset {
                    name: filename.into(),
                    browser_download_url: format!(
                        "https://github.com/{repo}/releases/download/{tag}/{filename}"
                    ),
                    digest: Some(format!("sha256:{}", "a".repeat(64))),
                }],
                tag_name: tag,
            })
            .unwrap();
        *self.cache[publisher as usize].lock().unwrap() = Some(CachedDownload {
            expires: Instant::now() + Duration::from_secs(60),
            result: Ok(download),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_the_platform_asset_from_the_publisher_with_a_digest() {
        let publisher = Publisher::Jq;
        let Some(filename) = publisher.filename() else {
            return;
        };
        let data = |url: String, digest: Option<String>| Release {
            tag_name: "jq-99.0.0".into(),
            assets: vec![Asset {
                name: filename.into(),
                browser_download_url: url,
                digest,
            }],
        };
        let url = format!("https://github.com/jqlang/jq/releases/download/jq-99.0.0/{filename}");
        let digest = format!("sha256:{}", "a".repeat(64));
        let download = publisher
            .download(data(url.clone(), Some(digest.clone())))
            .unwrap();
        assert_eq!(download.offer.version, "99.0.0");
        assert!(publisher.download(data(url, None)).is_err());
        assert!(
            publisher
                .download(data("https://example.org/jq".into(), Some(digest)))
                .is_err()
        );
    }
}
