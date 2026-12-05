use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use quick_xml::{Reader, events::Event};

use super::{command, executable, read};
use crate::catalog::{Kind, Offer};

pub(super) fn enrich(query: &str, offers: &mut [Offer]) {
    let Some(cli) = executable("appstreamcli") else {
        return;
    };
    if query.is_empty() {
        return;
    }
    let Ok(output) = read(command(&cli).args(["search", "--", query]), &[]) else {
        return;
    };
    let mut metadata = BTreeMap::new();
    for id in output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("Identifier:"))
        .map(str::trim)
        .filter(|id| super::validate_id(id).is_ok())
        .take(24)
    {
        let Ok(xml) = read(command(&cli).args(["dump", "--", id]), &[]) else {
            continue;
        };
        if let Some(component) = component(&xml) {
            for package in &component.packages {
                metadata.insert(package.clone(), component.clone());
            }
        }
    }
    for offer in offers {
        enrich_offer(offer, &metadata);
    }
}

pub(super) fn enrich_flatpak(offer: &mut Offer) {
    let Some(component) = &offer.component else {
        return;
    };
    if super::validate_id(&offer.key.origin).is_err() || super::validate_id(component).is_err() {
        return;
    }
    let Some(arch) = offer.key.id.split('/').nth(2) else {
        return;
    };
    if super::validate_id(arch).is_err() {
        return;
    }
    let data = if offer.key.scope == "user" {
        directories::BaseDirs::new().map(|dirs| dirs.data_dir().join("flatpak"))
    } else {
        Some(PathBuf::from("/var/lib/flatpak"))
    };
    let Some(data) = data else {
        return;
    };
    let icons = data
        .join("appstream")
        .join(&offer.key.origin)
        .join(arch)
        .join("active/icons");
    offer.icon = ["128x128", "64x64"]
        .into_iter()
        .map(|size| icons.join(size).join(format!("{component}.png")))
        .find(|icon| icon.is_file());
}

#[derive(Clone, Default)]
struct Component {
    id: String,
    name: String,
    summary: String,
    packages: Vec<String>,
    icons: Vec<String>,
    kind: Kind,
}

fn component(xml: &str) -> Option<Component> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut value = Component::default();
    let mut field = Vec::new();
    let mut depth = 0usize;
    let mut component_depth = None;
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                depth += 1;
                if tag.name().as_ref() == b"component" {
                    component_depth = Some(depth);
                    value.kind = tag.try_get_attribute("type").ok().flatten().map_or(
                        Kind::Package,
                        |attr| match attr.value.as_ref() {
                            b"desktop-application" => Kind::Desktop,
                            b"console-application" => Kind::CommandLine,
                            b"driver" | b"firmware" => Kind::Driver,
                            b"runtime" => Kind::Runtime,
                            _ => Kind::Package,
                        },
                    );
                }
                field.clear();
                if component_depth.is_some_and(|level| depth == level + 1)
                    && tag.try_get_attribute("xml:lang").ok().flatten().is_none()
                {
                    field.extend_from_slice(tag.name().as_ref());
                }
            }
            Event::Text(text) => {
                let decoded = text.xml_content().ok()?;
                let text = quick_xml::escape::unescape(&decoded).ok()?.into_owned();
                match field.as_slice() {
                    b"id" => value.id = text,
                    b"name" => value.name = text,
                    b"summary" => value.summary = text,
                    b"pkgname" => value.packages.push(text),
                    b"icon" => value.icons.push(text),
                    _ => {}
                }
            }
            Event::End(_) => {
                if Some(depth) == component_depth {
                    break;
                }
                depth = depth.saturating_sub(1);
                field.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    (!value.id.is_empty()).then_some(value)
}

fn enrich_offer(offer: &mut Offer, metadata: &BTreeMap<String, Component>) {
    let id = &offer.key.id;
    let plain_id = id.split_once(':').map_or(id.as_str(), |(name, _)| name);
    let unqualified = plain_id
        .rsplit_once('.')
        .filter(|(_, arch)| {
            ["x86_64", "aarch64", "noarch", "i686", "s390x", "ppc64le"].contains(arch)
        })
        .map_or(plain_id, |(name, _)| name);
    let Some(component) = metadata.get(plain_id).or_else(|| metadata.get(unqualified)) else {
        return;
    };
    offer.component = Some(component.id.trim_end_matches(".desktop").to_owned());
    if !component.name.is_empty() {
        offer.name.clone_from(&component.name);
    }
    if !component.summary.is_empty() {
        offer.summary.clone_from(&component.summary);
    }
    offer.kind = component.kind;
    offer.icon = component.icons.iter().find_map(|icon| {
        let icon = Path::new(icon);
        let filename = icon.file_name()?;
        let roots = [
            "/usr/share/pixmaps",
            "/usr/share/icons/hicolor/128x128/apps",
            "/usr/share/icons/hicolor/64x64/apps",
        ];
        roots
            .into_iter()
            .map(|dir| Path::new(dir).join(filename))
            .find(|path| path.is_file())
            .or_else(|| {
                [
                    "/var/cache/app-info/icons",
                    "/var/lib/app-info/icons",
                    "/var/cache/swcatalog/icons",
                ]
                .into_iter()
                .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
                .flat_map(|entry| {
                    ["128x128", "64x64"]
                        .into_iter()
                        .map(move |size| entry.path().join(size).join(filename))
                })
                .find(|path| path.is_file())
            })
    });
}
