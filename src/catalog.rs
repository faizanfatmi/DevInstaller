use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Backend {
    PackageKit,
    Apt,
    Dnf,
    Pacman,
    Zypper,
    WinGet,
    Homebrew,
    Flatpak,
    Chocolatey,
    AppImage,
    Download,
    Script,
    Local,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Self::PackageKit => "System packages",
            Self::Apt => "APT",
            Self::Dnf => "DNF",
            Self::Pacman => "pacman",
            Self::Zypper => "Zypper",
            Self::WinGet => "WinGet",
            Self::Homebrew => "Homebrew",
            Self::Flatpak => "Flatpak",
            Self::Chocolatey => "Chocolatey",
            Self::AppImage => "AppImage",
            Self::Download => "Direct download",
            Self::Script => "Installer script",
            Self::Local => "Local file",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Desktop,
    CommandLine,
    Library,
    Driver,
    Runtime,
    Sdk,
    #[default]
    Package,
}

impl Kind {
    pub fn is_app(self) -> bool {
        matches!(self, Self::Desktop | Self::CommandLine)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop app",
            Self::CommandLine => "Command-line tool",
            Self::Library => "Library",
            Self::Driver => "Driver",
            Self::Runtime => "Runtime",
            Self::Sdk => "SDK",
            Self::Package => "Package",
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
pub struct Key {
    pub backend: Backend,
    pub id: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub scope: String,
}

impl Key {
    pub fn new(backend: Backend, id: impl Into<String>) -> Self {
        Self {
            backend,
            id: id.into(),
            origin: String::new(),
            scope: String::new(),
        }
    }

    pub fn native_name(&self) -> &str {
        match self.backend {
            Backend::Apt => self.id.split(':').next().unwrap_or(&self.id),
            Backend::Dnf | Backend::Zypper => {
                self.id.rsplit_once('.').map_or(&self.id, |(name, _)| name)
            }
            _ => &self.id,
        }
    }

    pub fn label(&self) -> String {
        [self.backend.label(), &self.origin, &self.scope]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Offer {
    pub key: Key,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub icon: Option<PathBuf>,
    #[serde(skip)]
    pub remote_icon: Option<String>,
    #[serde(skip)]
    pub screenshots: Vec<Screenshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

impl Offer {
    pub fn new(key: Key, name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            key,
            name: name.into(),
            version: version.into(),
            summary: String::new(),
            kind: Kind::Package,
            component: None,
            icon: None,
            remote_icon: None,
            screenshots: Vec::new(),
            unavailable: None,
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        [&self.name, &self.key.id, &self.summary]
            .into_iter()
            .any(|value| value.to_lowercase().contains(&query))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Binary,
    AppImage,
    Sh,
    Bat,
    Ps1,
    Exe,
    Msi,
    App,
    Dmg,
    Pkg,
}

#[derive(Clone, Debug)]
pub struct Screenshot {
    pub url: String,
    pub caption: String,
}

// Match package identifiers that differ from their AppStream component IDs.
struct Alias {
    component: &'static str,
    package: &'static str,
    winget: &'static str,
    brew_origin: &'static str,
}

const ALIASES: &[Alias] = &[
    Alias {
        component: "org.videolan.VLC",
        package: "vlc",
        winget: "VideoLAN.VLC",
        brew_origin: "Cask",
    },
    Alias {
        component: "org.gimp.GIMP",
        package: "gimp",
        winget: "GIMP.GIMP.3",
        brew_origin: "Cask",
    },
    Alias {
        component: "io.neovim.nvim",
        package: "neovim",
        winget: "Neovim.Neovim",
        brew_origin: "Formula",
    },
    Alias {
        component: "org.jqlang.jq",
        package: "jq",
        winget: "jqlang.jq",
        brew_origin: "Formula",
    },
    Alias {
        component: "org.mozilla.firefox",
        package: "firefox",
        winget: "Mozilla.Firefox",
        brew_origin: "Cask",
    },
    Alias {
        component: "org.blender.Blender",
        package: "blender",
        winget: "BlenderFoundation.Blender",
        brew_origin: "Cask",
    },
    Alias {
        component: "org.inkscape.Inkscape",
        package: "inkscape",
        winget: "Inkscape.Inkscape",
        brew_origin: "Cask",
    },
];

impl Alias {
    fn source_id(&self, backend: Backend) -> Option<&'static str> {
        match backend {
            Backend::WinGet => Some(self.winget),
            Backend::PackageKit
            | Backend::Apt
            | Backend::Dnf
            | Backend::Pacman
            | Backend::Zypper
            | Backend::Chocolatey
            | Backend::Homebrew => Some(self.package),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Catalog;

impl Catalog {
    pub(crate) fn identity(&self, offer: &Offer) -> Identity {
        let key = &offer.key;
        let alias = ALIASES.iter().find(|alias| {
            alias.source_id(key.backend).is_some_and(|id| {
                (id == key.native_name()
                    || (key.backend == Backend::WinGet && id.eq_ignore_ascii_case(&key.id)))
                    && (key.backend != Backend::Homebrew || key.origin == alias.brew_origin)
            })
        });
        let component = alias
            .map(|alias| alias.component)
            .or(offer.component.as_deref())
            .map(|id| id.trim_end_matches(".desktop"))
            .filter(|id| !id.is_empty());
        component.map_or_else(
            || Identity::Source(offer.key.clone()),
            |id| Identity::Component(id.to_owned()),
        )
    }

    pub(crate) fn source_id(&self, component: &str, backend: Backend) -> Option<&'static str> {
        ALIASES
            .iter()
            .find(|alias| alias.component == component)?
            .source_id(backend)
    }

    pub(crate) fn component_for_appimage(&self, name: &str) -> Option<&'static str> {
        let mut matches = ALIASES.iter().filter(|alias| {
            alias.package.eq_ignore_ascii_case(name)
                || alias.winget.eq_ignore_ascii_case(name)
                || alias
                    .component
                    .rsplit('.')
                    .next()
                    .is_some_and(|id| id.eq_ignore_ascii_case(name))
        });
        let alias = matches.next()?;
        matches.next().is_none().then_some(alias.component)
    }

    pub fn products(&self, offers: impl IntoIterator<Item = Offer>) -> Vec<Product> {
        let mut groups = BTreeMap::<_, Vec<Offer>>::new();
        let mut seen = BTreeSet::new();
        for offer in offers {
            if !seen.insert(offer.key.clone()) {
                continue;
            }
            groups.entry(self.identity(&offer)).or_default().push(offer);
        }
        let mut products: Vec<_> = groups
            .into_iter()
            .map(|(identity, mut offers)| {
                offers.sort_by(|a, b| a.key.cmp(&b.key));
                Product { identity, offers }
            })
            .collect();
        products.sort_by_cached_key(|product| product.preferred().name.to_lowercase());
        products
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Identity {
    Component(String),
    Source(Key),
}

#[derive(Clone, Debug)]
pub struct Product {
    pub identity: Identity,
    pub offers: Vec<Offer>,
}

impl Product {
    pub fn preferred(&self) -> &Offer {
        &self.offers[0]
    }

    pub fn icon(&self) -> Option<&PathBuf> {
        self.offers.iter().find_map(|offer| offer.icon.as_ref())
    }

    pub fn remote_icon(&self) -> Option<&str> {
        self.offers
            .iter()
            .find_map(|offer| offer.remote_icon.as_deref())
    }

    pub fn screenshots(&self) -> &[Screenshot] {
        self.offers
            .iter()
            .map(|offer| offer.screenshots.as_slice())
            .find(|screenshots| !screenshots.is_empty())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_identity_merges_sources_without_merging_equal_names() {
        let catalog = Catalog;
        let offer = |backend, id, component: Option<&str>| {
            let mut offer = Offer::new(Key::new(backend, id), "Example", "1.0");
            offer.component = component.map(str::to_owned);
            offer
        };
        let products = catalog.products([
            offer(Backend::Flatpak, "example", Some("org.example.App")),
            offer(Backend::AppImage, "example", Some("org.example.App")),
            offer(Backend::Apt, "example", Some("org.example.App.desktop")),
            offer(Backend::Apt, "other", None),
        ]);
        assert_eq!(products.len(), 2);
        let merged = products
            .iter()
            .find(|product| product.offers.len() == 3)
            .unwrap();
        assert_eq!(merged.preferred().key.backend, Backend::Apt);
    }

    #[test]
    fn vlc_keeps_each_installation_under_its_component() {
        let catalog = Catalog;
        let native = Offer::new(Key::new(Backend::Pacman, "vlc"), "vlc", "3.0.24");
        let mut flatpak = Offer::new(
            Key::new(Backend::Flatpak, "app/org.videolan.VLC/x86_64/stable"),
            "VLC",
            "3.0.23",
        );
        flatpak.component = Some("org.videolan.VLC".into());
        flatpak.key.origin = "flathub".into();
        flatpak.key.scope = "user".into();
        let mut system_flatpak = flatpak.clone();
        system_flatpak.key.scope = "system".into();

        let expected = Identity::Component("org.videolan.VLC".into());
        for offer in [&native, &flatpak, &system_flatpak] {
            assert_eq!(catalog.products([offer.clone()])[0].identity, expected);
        }
        let products = catalog.products([native, flatpak, system_flatpak]);
        assert_eq!(products.len(), 1);
        assert_eq!(products[0].offers.len(), 3);
    }
}
