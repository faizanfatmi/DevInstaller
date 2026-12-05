use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use quick_xml::{Reader, events::Event};

use super::{SystemProvider, command, executable, read};
use crate::catalog::{Backend, Kind, Offer};

pub(super) fn enrich(provider: &SystemProvider, query: &str, offers: &mut Vec<Offer>) {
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
        .filter_map(|line| line.split_whitespace().next())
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
    let package_ids = offers
        .iter()
        .map(|offer| offer.key.native_name())
        .collect::<std::collections::BTreeSet<_>>();
    let additional = std::thread::scope(|scope| {
        metadata
            .keys()
            .filter(|key| !package_ids.contains(key.as_str()))
            .take(6)
            .map(|package| {
                scope.spawn(move || {
                    provider
                        .linux_search(package)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|offer| offer.key.native_name() == package.as_str())
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|request| request.join().ok())
            .flatten()
            .collect::<Vec<_>>()
    });
    offers.extend(additional);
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
                            b"library" => Kind::Library,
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
    let Some(component) = metadata.get(offer.key.native_name()) else {
        return;
    };
    offer.component = Some(component.id.trim_end_matches(".desktop").to_owned());
    if !component.name.is_empty() {
        offer.name.clone_from(&component.name);
    }
    if !component.summary.is_empty() {
        offer.summary.clone_from(&component.summary);
    }
    if component.kind != Kind::Package {
        offer.kind = component.kind;
    }
    offer.icon = component.icons.iter().find_map(|icon| {
        let icon = Path::new(icon);
        let basename = icon.file_name()?;
        let fallback = format!("{}.png", basename.to_string_lossy());
        let filename = if icon.extension().is_none() {
            std::ffi::OsStr::new(&fallback)
        } else {
            basename
        };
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

pub(crate) fn populate_desktop_metadata<'a>(offers: impl IntoIterator<Item = &'a mut Offer>) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let missing: Vec<_> = offers
        .into_iter()
        .filter(|offer| {
            offer.icon.is_none()
                || (offer.component.is_none() && offer.key.backend <= Backend::Zypper)
        })
        .collect();
    if missing.is_empty() {
        return;
    }

    let native: BTreeSet<_> = missing
        .iter()
        .filter_map(|offer| (offer.key.backend <= Backend::Zypper).then_some(offer.key.backend))
        .collect();
    let mut local = LocalIcons::load();
    for backend in native {
        local.map_packages(backend);
    }
    for offer in missing {
        if offer.key.backend == Backend::Flatpak {
            enrich_flatpak(offer);
        }
        if offer.icon.is_none() {
            offer.icon = local.find(offer);
        }
        if offer.component.is_none()
            && let Some(id) = local.component(offer)
        {
            offer.component = Some(id.to_owned());
            offer.kind = Kind::Desktop;
        }
    }
}

#[derive(Default)]
struct LocalIcons {
    images: BTreeMap<String, PathBuf>,
    desktop: BTreeMap<String, String>,
    launchers: BTreeMap<PathBuf, String>,
    packages: BTreeMap<(Backend, String), PathBuf>,
    components: BTreeMap<(Backend, String), BTreeSet<String>>,
}

impl LocalIcons {
    fn load() -> Self {
        let mut roots = Vec::new();
        if let Some(dirs) = directories::BaseDirs::new() {
            roots.push(dirs.data_dir().to_path_buf());
        }
        let system = std::env::var_os("XDG_DATA_DIRS")
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        roots.extend(std::env::split_paths(&system).filter(|path| path.is_absolute()));

        let mut index = Self::default();
        for root in roots {
            for folder in [
                "icons/hicolor/scalable/apps",
                "icons/hicolor/256x256/apps",
                "icons/hicolor/128x128/apps",
                "icons/hicolor/64x64/apps",
                "icons/hicolor/48x48/apps",
                "pixmaps",
            ] {
                for entry in std::fs::read_dir(root.join(folder))
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    let path = entry.path();
                    if let Some(stem) = path.file_stem().and_then(|name| name.to_str())
                        && matches!(
                            path.extension().and_then(|ext| ext.to_str()),
                            Some("png" | "svg" | "webp" | "ico")
                        )
                    {
                        index.images.entry(stem.to_owned()).or_insert(path);
                    }
                }
            }
            for entry in std::fs::read_dir(root.join("applications"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "desktop") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
                    continue;
                };
                if let Ok(contents) = std::fs::read_to_string(&path) {
                    let icon = desktop_icon_name(&contents).unwrap_or_default();
                    if !icon.is_empty() {
                        index
                            .desktop
                            .entry(stem.into())
                            .or_insert_with(|| icon.to_owned());
                    }
                    index.launchers.insert(path, icon.to_owned());
                }
            }
        }
        index
    }

    fn map_packages(&mut self, backend: Backend) {
        let rpm = ["-qf", "--queryformat", r"[%{=NAME}\t%{FILENAMES}\n]"];
        let (program, args): (_, &[&str]) = match backend {
            Backend::Pacman => ("pacman", &["-Qo"]),
            Backend::Apt => ("dpkg-query", &["-S"]),
            Backend::Dnf | Backend::Zypper => ("rpm", &rpm),
            _ => return,
        };
        let Some(program) = executable(program) else {
            return;
        };
        if self.launchers.is_empty() {
            return;
        }
        let paths: Vec<_> = self
            .launchers
            .keys()
            .filter(|path| path.starts_with("/usr"))
            .collect();
        for batch in paths.chunks(192) {
            let Ok(output) = read(command(&program).args(args).arg("--").args(batch), &[1]) else {
                continue;
            };
            for (path, package) in output
                .lines()
                .filter_map(|line| launcher_owner(backend, line))
            {
                let path = Path::new(path);
                let Some(reference) = self.launchers.get(path) else {
                    continue;
                };
                let key = (backend, package.to_owned());
                if let Some(icon) = self.image(reference) {
                    self.packages.entry(key.clone()).or_insert(icon);
                }
                if let Some(id) = desktop_component_id(path) {
                    self.components
                        .entry(key)
                        .or_default()
                        .insert(id.to_owned());
                }
            }
        }
    }

    fn component(&self, offer: &Offer) -> Option<&str> {
        let ids = self
            .components
            .get(&(offer.key.backend, offer.key.native_name().to_owned()))?;
        ids.first().filter(|_| ids.len() == 1).map(String::as_str)
    }

    fn image(&self, reference: &str) -> Option<PathBuf> {
        let path = Path::new(reference);
        if path.is_absolute() && path.is_file() {
            return Some(path.to_path_buf());
        }
        self.images.get(reference).cloned()
    }

    fn find(&self, offer: &Offer) -> Option<PathBuf> {
        let native_name = offer.key.native_name();
        if let Some(icon) = self
            .packages
            .get(&(offer.key.backend, native_name.to_owned()))
        {
            return Some(icon.clone());
        }
        [offer.component.as_deref(), Some(native_name)]
            .into_iter()
            .flatten()
            .find_map(|name| {
                let reference = self.desktop.get(name).map_or(name, String::as_str);
                self.image(reference).or_else(|| self.image(name))
            })
    }
}

fn launcher_owner(backend: Backend, line: &str) -> Option<(&str, &str)> {
    let (path, package) = match backend {
        Backend::Pacman => {
            let (path, detail) = line.rsplit_once(" is owned by ")?;
            (path, detail.split_whitespace().next()?)
        }
        Backend::Apt => {
            let (package, path) = line.split_once(": ")?;
            (path, package.split(':').next()?)
        }
        Backend::Dnf | Backend::Zypper => {
            let (package, path) = line.split_once('\t')?;
            (path, package)
        }
        _ => return None,
    };
    (super::validate_id(package).is_ok() && Path::new(path).is_absolute())
        .then_some((path, package))
}

fn desktop_component_id(path: &Path) -> Option<&str> {
    let id = path.file_stem()?.to_str()?;
    // A legacy basename such as `vlc.desktop` is only an icon hint.
    let mut parts = id.split('.');
    (parts.clone().count() >= 3
        && parts.all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"_-".contains(&ch))
        }))
    .then_some(id)
}

fn desktop_icon_name(contents: &str) -> Option<&str> {
    contents
        .lines()
        .skip_while(|line| line.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
        .find_map(|line| line.trim().strip_prefix("Icon="))
        .filter(|icon| !icon.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{Backend, desktop_icon_name, launcher_owner};

    #[test]
    fn reads_package_owners_without_confusing_launcher_and_package_names() {
        assert_eq!(
            launcher_owner(
                Backend::Pacman,
                "/usr/share/applications/Brave Browser.desktop is owned by brave-bin 1.2"
            ),
            Some(("/usr/share/applications/Brave Browser.desktop", "brave-bin"))
        );
        assert_eq!(
            launcher_owner(
                Backend::Apt,
                "example:amd64: /usr/share/applications/org.example.App.desktop"
            ),
            Some(("/usr/share/applications/org.example.App.desktop", "example"))
        );
    }

    #[test]
    fn uses_the_app_icon_and_ignores_desktop_action_icons() {
        let entry =
            "[Desktop Entry]\nName=Example\nIcon=example\n[Desktop Action Edit]\nIcon=edit\n";
        assert_eq!(desktop_icon_name(entry), Some("example"));
        let action_only = "[Desktop Entry]\nName=Example\n[Desktop Action Edit]\nIcon=edit\n";
        assert_eq!(desktop_icon_name(action_only), None);
    }
}
