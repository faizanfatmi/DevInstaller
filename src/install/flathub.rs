use anyhow::Result;
use serde::Deserialize;

use crate::{
    catalog::{Backend, Key, Kind, Offer},
    providers::{self, Log, SystemProvider},
};

use super::appimage_hub::read_url;

#[derive(Deserialize)]
struct Application {
    id: String,
    name: String,
    summary: Option<String>,
    bundle: Bundle,
    #[serde(default)]
    releases: Vec<Release>,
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

pub(super) fn offer(component: &str) -> Result<Option<Offer>> {
    if !cfg!(target_os = "linux") || !component_id(component) {
        return Ok(None);
    }
    let app: Application = serde_json::from_str(&read_url(
        &format!("https://flathub.org/api/v2/appstream/{component}"),
        1024 * 1024,
    )?)?;
    let [kind, id, arch, branch] = app.bundle.value.split('/').collect::<Vec<_>>()[..] else {
        return Ok(None);
    };
    if app.id != component || kind != "app" || id != component || branch != "stable" {
        return Ok(None);
    }
    let current_arch = match std::env::consts::ARCH {
        "x86" => "i386",
        arch => arch,
    };
    if arch != current_arch {
        let platforms: Platforms = serde_json::from_str(&read_url(
            &format!("https://flathub.org/api/v2/summary/{component}"),
            1024 * 1024,
        )?)?;
        if !platforms.arches.iter().any(|arch| arch == current_arch) {
            return Ok(None);
        }
    }
    let mut key = Key::new(
        Backend::Flatpak,
        format!("app/{component}/{current_arch}/stable"),
    );
    key.origin = "flathub".into();
    key.scope = "user".into();
    let version = app
        .releases
        .into_iter()
        .find(|release| release.kind.as_deref().is_none_or(|kind| kind == "stable"))
        .map(|release| release.version)
        .unwrap_or_default();
    let mut offer = Offer::new(key, app.name, version);
    offer.component = Some(app.id);
    offer.kind = Kind::Desktop;
    offer.summary = app.summary.unwrap_or_default();
    Ok(Some(offer))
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
