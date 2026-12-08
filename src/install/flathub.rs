use anyhow::Result;
use serde::Deserialize;

use crate::{
    catalog::{Backend, Key, Kind, Offer, Screenshot},
    providers::{self, Log, SystemProvider},
};

use super::appimage_hub::read_url;

#[derive(Deserialize)]
pub(super) struct Application {
    id: String,
    name: String,
    summary: Option<String>,
    bundle: Option<Bundle>,
    icon: Option<String>,
    screenshots: Option<Vec<AppStreamScreenshot>>,
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Deserialize)]
struct AppStreamScreenshot {
    caption: Option<String>,
    #[serde(default)]
    sizes: Vec<ScreenshotSize>,
}

#[derive(Deserialize)]
struct ScreenshotSize {
    src: String,
    width: String,
}

#[derive(Deserialize)]
struct Bundle {
    value: String,
}

#[derive(Deserialize)]
struct Release {
    version: String,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Platforms {
    arches: Vec<String>,
}

pub(super) fn application(component: &str) -> Result<Option<Application>> {
    if !component_id(component) {
        return Ok(None);
    }
    let app: Application = serde_json::from_str(&read_url(
        &format!("https://flathub.org/api/v2/appstream/{component}"),
        2 * 1024 * 1024,
    )?)?;
    Ok((app.id == component).then_some(app))
}

impl Application {
    pub fn offer(&self) -> Result<Option<Offer>> {
        let Some(bundle) = &self.bundle else {
            return Ok(None);
        };
        let mut parts = bundle.value.split('/');
        let (Some("app"), Some(id), Some(arch), Some("stable"), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Ok(None);
        };
        if !cfg!(target_os = "linux") || self.id != id {
            return Ok(None);
        }
        let current_arch = match std::env::consts::ARCH {
            "x86" => "i386",
            arch => arch,
        };
        if arch != current_arch {
            let platforms: Platforms = serde_json::from_str(&read_url(
                &format!("https://flathub.org/api/v2/summary/{id}"),
                1024 * 1024,
            )?)?;
            if !platforms.arches.iter().any(|arch| arch == current_arch) {
                return Ok(None);
            }
        }
        let mut key = Key::new(Backend::Flatpak, format!("app/{id}/{current_arch}/stable"));
        key.origin = "flathub".into();
        key.scope = "user".into();
        let version = self
            .releases
            .iter()
            .find(|release| release.kind.as_deref().is_none_or(|kind| kind == "stable"))
            .map(|release| release.version.as_str())
            .unwrap_or_default();
        let mut offer = Offer::new(key, &self.name, version);
        offer.component = Some(self.id.clone());
        offer.kind = Kind::Desktop;
        offer.summary = self.summary.clone().unwrap_or_default();
        Ok(Some(offer))
    }

    pub fn artwork(self) -> (Option<String>, Vec<Screenshot>) {
        let icon = self.icon.filter(|url| hosted_artwork(url));
        let screenshots = self
            .screenshots
            .into_iter()
            .flatten()
            .filter_map(|shot| {
                let size = shot
                    .sizes
                    .into_iter()
                    .filter(|size| hosted_artwork(&size.src))
                    .filter_map(|size| Some((size.width.parse::<u32>().ok()?, size.src)))
                    .min_by_key(|(width, _)| width.abs_diff(752))?;
                Some(Screenshot {
                    url: size.1,
                    caption: shot.caption.unwrap_or_default(),
                })
            })
            .collect();
        (icon, screenshots)
    }
}

fn hosted_artwork(url: &str) -> bool {
    url.starts_with("https://dl.flathub.org/")
}

fn component_id(id: &str) -> bool {
    id.split('.').count() >= 3
        && id.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"_-".contains(&ch))
        })
}

pub(super) fn is_user_key(key: &Key) -> bool {
    cfg!(target_os = "linux")
        && key.backend == Backend::Flatpak
        && key.origin == "flathub"
        && key.scope == "user"
}

pub(super) fn ensure_remote(provider: &SystemProvider, log: &Log<'_>) -> Result<()> {
    let output = providers::read(
        provider
            .command()
            .args(["remotes", "--user", "--columns=name"]),
        &[],
    )?;
    if !output.lines().any(|line| line.trim() == "flathub") {
        providers::run(
            provider.command().args([
                "remote-add",
                "--user",
                "--if-not-exists",
                "flathub",
                "https://dl.flathub.org/repo/flathub.flatpakrepo",
            ]),
            log,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_publisher_artwork_with_its_caption() {
        let app: Application = serde_json::from_str(
            r#"{
                "id": "org.example.App",
                "name": "Example",
                "releases": [],
                "icon": "https://dl.flathub.org/media/icon.png",
                "screenshots": [
                    {
                        "caption": "Artwork by Example Author",
                        "sizes": [
                            {"src": "https://dl.flathub.org/media/large.png", "width": "1920"},
                            {"src": "https://dl.flathub.org/media/medium.png", "width": "752"}
                        ]
                    },
                    {"sizes": [{"src": "https://other.example/untrusted.png", "width": "752"}]}
                ]
            }"#,
        )
        .unwrap();
        let (icon, screenshots) = app.artwork();
        assert_eq!(
            icon.as_deref(),
            Some("https://dl.flathub.org/media/icon.png")
        );
        assert_eq!(screenshots.len(), 1);
        assert_eq!(
            screenshots[0].url,
            "https://dl.flathub.org/media/medium.png"
        );
        assert_eq!(screenshots[0].caption, "Artwork by Example Author");
    }
}
