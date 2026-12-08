mod appimage_hub;
mod flathub;
mod payload;
mod release;
#[cfg(windows)]
pub(crate) mod windows;

use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{Backend, Catalog, Format, Identity, Key, Kind, Offer, Product},
    providers::{self, Log, Operation, Provider, SystemProvider, Update},
};
use payload::{download, hash_file, install_payload, is_portable, run_installer};
use release::Publisher;

#[derive(Debug, Default)]
pub struct Snapshot {
    pub products: Vec<Product>,
    pub updates: Vec<Update>,
    pub messages: Vec<String>,
}

pub struct Store {
    catalog: Catalog,
    providers: Vec<SystemProvider>,
    root: PathBuf,
    bin: PathBuf,
    releases: release::Releases,
    appimages: Option<appimage_hub::Hub>,
}

#[derive(Clone, Debug)]
pub struct LocalFile {
    pub path: PathBuf,
    pub format: Format,
    pub elevate: bool,
}

impl LocalFile {
    pub fn open(path: PathBuf, portable: bool, elevate: bool) -> Result<Self> {
        #[cfg(windows)]
        let path = dunce::canonicalize(path)?;
        #[cfg(not(windows))]
        let path = path.canonicalize()?;
        let extension = path
            .extension()
            .and_then(|part| part.to_str())
            .unwrap_or_default()
            .to_lowercase();
        let os = std::env::consts::OS;
        let format = match (os, extension.as_str(), portable) {
            ("linux", "appimage", _) => Format::AppImage,
            ("linux" | "macos", "sh", false) => Format::Sh,
            ("windows", "bat" | "cmd", false) => Format::Bat,
            ("windows", "ps1", false) => Format::Ps1,
            ("windows", "msi", false) => Format::Msi,
            ("windows", "exe", false) => Format::Exe,
            ("macos", "app", _) => Format::App,
            ("macos", "dmg", false) => Format::Dmg,
            ("macos", "pkg", false) => Format::Pkg,
            ("windows", "exe", true) | ("linux" | "macos", _, true) => Format::Binary,
            _ => bail!("Unsupported installer type on this platform"),
        };
        anyhow::ensure!(
            if format == Format::App {
                path.is_dir()
            } else {
                path.is_file()
            },
            "Choose a valid local installer"
        );
        Ok(Self {
            path,
            format,
            elevate: elevate && !is_portable(format),
        })
    }

    pub fn description(&self) -> String {
        let method = match self.format {
            Format::Sh => payload::shell_for(&self.path),
            Format::Bat => "Command Prompt",
            Format::Ps1 => "PowerShell",
            Format::Msi => "Windows Installer",
            Format::Pkg => "macOS Installer",
            Format::Exe => "Windows executable",
            Format::Binary => "Managed portable executable",
            Format::AppImage => "Managed AppImage",
            Format::App => "Copy to your Applications folder",
            Format::Dmg => "Mount disk image and copy its application",
        };
        format!(
            "{}\n{method}\n{}",
            self.path.display(),
            if self.elevate || self.format == Format::Pkg {
                "Administrator approval required"
            } else {
                "Runs as your user"
            }
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Receipt {
    offer: Offer,
    #[serde(default)]
    files: Vec<PathBuf>,
    check: Option<PathBuf>,
    path_dir: Option<PathBuf>,
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    expected_digest: Option<String>,
    #[serde(default)]
    previous: Option<Box<Receipt>>,
    #[serde(default)]
    removing: bool,
}

struct TransactionLock(File);

impl Drop for TransactionLock {
    fn drop(&mut self) {
        // Release the lock even when a concurrently spawned child briefly
        // inherits the open file description before exec.
        let _ = self.0.unlock();
    }
}

impl Store {
    pub fn open() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("io", "DevInstaller", "DevInstaller")
            .context("Could not locate your application data directory")?;
        let root = dirs.data_local_dir().to_path_buf();
        let bin = if cfg!(windows) {
            root.join("bin")
        } else {
            let dirs = directories::BaseDirs::new().context("No home directory")?;
            dirs.executable_dir()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| dirs.home_dir().join(".local/bin"))
        };
        let store = Self {
            catalog: Catalog,
            providers: providers::detect(),
            root,
            bin,
            releases: release::Releases::default(),
            appimages: cfg!(target_os = "linux").then(appimage_hub::Hub::default),
        };
        fs::create_dir_all(&store.root)?;
        store.db()?;
        Ok(store)
    }

    fn active_providers(&self) -> Vec<SystemProvider> {
        let mut providers = self.providers.clone();
        if self.appimages.is_some()
            && !providers
                .iter()
                .any(|provider| provider.backend == Backend::Flatpak)
        {
            providers.extend(SystemProvider::detect(Backend::Flatpak, "flatpak"));
        }
        providers
    }

    fn db(&self) -> Result<Connection> {
        let db = Connection::open(self.root.join("installations.sqlite3"))?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS receipts (
            source TEXT PRIMARY KEY, receipt TEXT NOT NULL
        ); CREATE TABLE IF NOT EXISTS jobs (
            source TEXT PRIMARY KEY, operation TEXT NOT NULL
        );",
        )?;
        Ok(db)
    }

    fn lock(&self) -> Result<TransactionLock> {
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("transactions.lock"))?;
        lock.try_lock()
            .context("Another DevInstaller transaction is active")?;
        Ok(TransactionLock(lock))
    }

    pub fn search(&self, query: &str) -> Snapshot {
        let mut result = Snapshot::default();
        let mut offers = Vec::new();
        std::thread::scope(|scope| {
            let releases = Publisher::ALL
                .into_iter()
                .filter(|publisher| {
                    publisher.filename().is_some() && publisher.offer("").matches(query)
                })
                .map(|publisher| {
                    (
                        publisher,
                        scope.spawn(move || self.releases.latest(publisher)),
                    )
                })
                .collect::<Vec<_>>();
            let hub = self
                .appimages
                .as_ref()
                .map(|hub| scope.spawn(move || hub.entries()));
            let requests: Vec<_> = self
                .active_providers()
                .into_iter()
                .map(|provider| {
                    (
                        provider.label(),
                        scope.spawn(move || provider.search(query)),
                    )
                })
                .collect();
            for (label, request) in requests {
                match request.join() {
                    Ok(Ok(found)) => offers.extend(found),
                    Ok(Err(error)) => result.messages.push(format!("{label} · {error:#}")),
                    Err(_) => result
                        .messages
                        .push(format!("{label} search stopped unexpectedly")),
                }
            }
            for (publisher, request) in releases {
                let name = publisher.offer("").name;
                match request.join() {
                    Ok(Ok(download)) => offers.push(download.offer),
                    Ok(Err(error)) => result.messages.push(format!("{name} releases · {error:#}")),
                    Err(_) => result
                        .messages
                        .push(format!("{name} release search stopped unexpectedly")),
                }
            }
            if let Some(hub) = hub {
                match hub.join() {
                    Ok(Ok(entries)) => offers.extend(
                        entries
                            .iter()
                            .map(|entry| entry.offer(&self.catalog))
                            .filter(|offer| query.is_empty() || offer.matches(query)),
                    ),
                    Ok(Err(error)) => result.messages.push(format!("AppImageHub · {error:#}")),
                    Err(_) => result
                        .messages
                        .push("AppImageHub search stopped unexpectedly".into()),
                }
            }
        });
        providers::populate_desktop_metadata(&mut offers);
        result.products = self.catalog.products(offers);
        if !query.is_empty() {
            let q = query.to_lowercase();
            result.products.sort_by_cached_key(|product| {
                let offer = product.preferred();
                let name = offer.name.to_lowercase();
                let rank = if name == q || offer.key.id.eq_ignore_ascii_case(query) {
                    0
                } else if name.starts_with(&q) {
                    1
                } else {
                    2
                };
                (rank, name)
            });
        }
        result
    }

    pub fn details(&self, mut product: Product, installed_only: bool) -> Product {
        let (additional, artwork) = std::thread::scope(|scope| {
            let component = match &product.identity {
                Identity::Component(component) => Some(component.as_str()),
                Identity::Source(_) => None,
            };
            let appstream = component
                .filter(|_| {
                    self.appimages.is_some()
                        || product
                            .offers
                            .iter()
                            .any(|offer| offer.kind == Kind::Desktop)
                })
                .map(|id| scope.spawn(move || flathub::application(id)));
            let mut additional = Vec::new();
            if !installed_only {
                let appimages = scope.spawn(|| self.linked_appimages(&product));
                if let Some(component) = component {
                    additional = self.linked_sources(&product, component);
                }
                additional.extend(appimages.join().unwrap_or_default());
            }

            let artwork = appstream
                .and_then(|request| request.join().ok()?.ok().flatten())
                .map(|app| {
                    if !installed_only
                        && self.appimages.is_some()
                        && !product.offers.iter().chain(&additional).any(|offer| {
                            offer.key.backend == Backend::Flatpak && offer.key.origin == "flathub"
                        })
                        && let Ok(Some(mut offer)) = app.offer()
                    {
                        if !self
                            .providers
                            .iter()
                            .any(|provider| provider.backend <= Backend::Zypper)
                            && SystemProvider::detect(Backend::Flatpak, "flatpak").is_none()
                        {
                            offer.unavailable =
                                Some("Flatpak is unavailable on this system".into());
                        }
                        additional.push(offer);
                    }
                    app.artwork()
                });
            (additional, artwork)
        });
        if !additional.is_empty() {
            let mut offers = additional;
            offers.extend(product.offers);
            product = self
                .catalog
                .products(offers)
                .pop()
                .expect("matching sources form a product");
        }
        if let Some((icon, screenshots)) = artwork {
            let offer = &mut product.offers[0];
            if icon.is_some() {
                offer.remote_icon = icon;
            }
            if !screenshots.is_empty() {
                offer.screenshots = screenshots;
            }
        }
        product
    }

    fn linked_appimages(&self, product: &Product) -> Vec<Offer> {
        if let Some(hub) = &self.appimages
            && let Ok(entries) = hub.entries()
        {
            return entries
                .iter()
                .filter(|entry| entry.matches(&self.catalog, &product.identity))
                .map(|entry| {
                    let mut offer = entry.offer(&self.catalog);
                    match entry.asset() {
                        Ok(asset) => offer.version = asset.version,
                        Err(_) => {
                            offer.unavailable =
                                Some("No compatible AppImage download is available".into())
                        }
                    }
                    offer
                })
                .collect();
        }
        Vec::new()
    }

    fn linked_sources(&self, product: &Product, component: &str) -> Vec<Offer> {
        let name = &product.preferred().name;
        let mut additional = std::thread::scope(|scope| {
            let requests: Vec<_> = self
                .active_providers()
                .into_iter()
                .filter(|provider| {
                    provider.backend == Backend::Flatpak
                        || !product
                            .offers
                            .iter()
                            .any(|offer| offer.key.backend == provider.backend)
                })
                .filter_map(|provider| {
                    let mut queries: BTreeSet<_> = self
                        .catalog
                        .source_id(component, provider.backend)
                        .into_iter()
                        .collect();
                    if provider.backend == Backend::Flatpak {
                        queries.insert(component);
                    } else if queries.is_empty() && provider.backend <= Backend::Zypper {
                        queries.insert(name.as_str());
                    }
                    (!queries.is_empty()).then(|| {
                        scope.spawn(move || {
                            queries
                                .into_iter()
                                .filter_map(|query| provider.search(query).ok())
                                .flatten()
                                .collect::<Vec<_>>()
                        })
                    })
                })
                .collect();
            requests
                .into_iter()
                .filter_map(|request| request.join().ok())
                .flatten()
                .collect::<Vec<_>>()
        });
        providers::populate_desktop_metadata(&mut additional);
        additional.extend(
            Publisher::ALL
                .into_iter()
                .filter(|publisher| {
                    publisher.filename().is_some()
                        && publisher.offer("").component.as_deref() == Some(component)
                })
                .filter_map(|publisher| self.releases.latest(publisher).ok())
                .map(|download| download.offer),
        );
        additional.retain(|offer| self.catalog.identity(offer) == product.identity);
        additional
    }

    pub fn inventory(&self, include_updates: bool) -> Snapshot {
        let mut snapshot = Snapshot::default();
        let mut installed = Vec::new();
        match self
            .db()
            .and_then(|db| self.reconcile(&db, &mut snapshot.messages))
        {
            Ok(receipts) => {
                for receipt in receipts {
                    if !receipt.pending
                        && !receipt.removing
                        && receipt.check.as_ref().is_none_or(|file| file.exists())
                    {
                        if include_updates
                            && appimage_hub::is_key(&receipt.offer.key)
                            && let Ok((offer, _)) = self.hub_asset(&receipt.offer.key)
                            && is_newer(&offer.version, &receipt.offer.version)
                        {
                            snapshot.updates.push(Update {
                                installed: receipt.offer.clone(),
                                available: offer.version,
                            });
                        }
                        if include_updates
                            && let Some(publisher) = Publisher::for_key(&receipt.offer.key)
                        {
                            match self.releases.latest(publisher) {
                                Ok(download)
                                    if is_newer(
                                        &download.offer.version,
                                        &receipt.offer.version,
                                    ) =>
                                {
                                    snapshot.updates.push(Update {
                                        installed: receipt.offer.clone(),
                                        available: download.offer.version,
                                    });
                                }
                                Ok(_) => {}
                                Err(error) => snapshot.messages.push(format!(
                                    "Could not check updates for {} · {error:#}",
                                    receipt.offer.name
                                )),
                            }
                        }
                        installed.push(receipt.offer);
                    }
                }
            }
            Err(error) => snapshot
                .messages
                .push(format!("Installation records · {error:#}")),
        }
        std::thread::scope(|scope| {
            let requests: Vec<_> = self
                .active_providers()
                .into_iter()
                .map(|provider| {
                    (
                        provider.label(),
                        scope.spawn(move || {
                            if include_updates {
                                provider.updates().map(|updates| (Vec::new(), updates))
                            } else {
                                provider
                                    .installed()
                                    .map(|installed| (installed, Vec::new()))
                            }
                        }),
                    )
                })
                .collect();
            for (label, request) in requests {
                match request.join() {
                    Ok(Ok((inventory, updates))) => {
                        installed.extend(inventory);
                        snapshot.updates.extend(updates);
                    }
                    Ok(Err(error)) => snapshot.messages.push(format!("{label} · {error:#}")),
                    Err(_) => snapshot
                        .messages
                        .push(format!("{label} inventory stopped unexpectedly")),
                }
            }
        });
        providers::populate_desktop_metadata(
            installed.iter_mut().chain(
                snapshot
                    .updates
                    .iter_mut()
                    .map(|update| &mut update.installed),
            ),
        );
        snapshot.products = self.catalog.products(installed);
        snapshot
            .updates
            .sort_by_cached_key(|update| update.installed.name.to_lowercase());
        snapshot
    }

    pub fn apply(&self, key: &Key, operation: Operation, log: &Log<'_>) -> Result<()> {
        let _lock = self.lock()?;
        let db = self.db()?;
        let mut messages = Vec::new();
        self.reconcile_locked(&db, &mut messages)?;
        for message in messages {
            log(message);
        }
        let mut provider = self
            .active_providers()
            .into_iter()
            .find(|provider| provider.backend == key.backend);
        if operation == Operation::Install && flathub::is_user_key(key) {
            providers::validate_id(&key.id)?;
            if provider.is_none() {
                let native = self
                    .providers
                    .iter()
                    .find(|provider| provider.backend <= Backend::Zypper)
                    .context("Flatpak is unavailable on this system")?;
                log("Installing the Flatpak package manager".into());
                native.apply(
                    &Key::new(native.backend, "flatpak"),
                    Operation::Install,
                    log,
                )?;
                provider = SystemProvider::detect(Backend::Flatpak, "flatpak");
            }
            flathub::ensure_remote(
                provider
                    .as_ref()
                    .context("Flatpak could not be started after setup")?,
                log,
            )?;
        }
        if let Some(provider) = provider {
            let source = serde_json::to_string(key)?;
            db.execute("INSERT INTO jobs VALUES (?1, ?2) ON CONFLICT(source) DO UPDATE SET operation=excluded.operation",
                params![source, operation.label()])?;
            let result = provider.apply(key, operation, log);
            db.execute("DELETE FROM jobs WHERE source = ?1", [&source])?;
            #[cfg(windows)]
            if result.is_ok() && operation != Operation::Remove {
                windows::refresh_environment();
            }
            return result;
        }
        if operation == Operation::Remove {
            return self.remove(&db, key);
        }
        if appimage_hub::is_key(key) {
            let (offer, asset) = self.hub_asset(key)?;
            if operation == Operation::Update {
                let installed =
                    Self::receipt(&db, key)?.context("Installation record no longer exists")?;
                anyhow::ensure!(
                    is_newer(&offer.version, &installed.offer.version),
                    "No newer compatible asset is available"
                );
            }
            let stage = tempfile::tempdir_in(&self.root)?;
            let payload =
                payload::download_appimage(&asset.url, asset.sha256.as_deref(), stage.path(), log)?;
            let filename = format!("{}.AppImage", key.id);
            return self.install(
                &db,
                offer,
                InstallRequest {
                    source: &payload,
                    format: Format::AppImage,
                    executable: Some(&filename),
                    check: None,
                    elevate: false,
                },
                log,
            );
        }
        let publisher =
            Publisher::for_key(key).context("This installation source is unavailable")?;
        let release = self.releases.latest(publisher)?;
        if operation == Operation::Update {
            let installed =
                Self::receipt(&db, key)?.context("Installation record no longer exists")?;
            anyhow::ensure!(
                is_newer(&release.offer.version, &installed.offer.version),
                "No newer compatible asset is available"
            );
        }
        let staging = tempfile::tempdir_in(&self.root)?;
        let payload = if release.format == Format::AppImage {
            payload::download_appimage(&release.url, Some(&release.sha256), staging.path(), log)?
        } else {
            download(
                &release.url,
                &release.sha256,
                release.format,
                staging.path(),
                log,
            )?
        };
        self.install(
            &db,
            release.offer,
            InstallRequest {
                source: &payload,
                format: release.format,
                executable: Some(release.executable),
                check: None,
                elevate: false,
            },
            log,
        )
    }

    fn hub_asset(&self, key: &Key) -> Result<(Offer, appimage_hub::Asset)> {
        let entries = self
            .appimages
            .as_ref()
            .context("AppImageHub is unavailable on this platform")?
            .entries()?;
        let entry = entries
            .iter()
            .find(|entry| entry.name() == key.id)
            .context("The AppImageHub entry is unavailable")?;
        let mut offer = entry.offer(&self.catalog);
        let asset = entry.asset()?;
        offer.version.clone_from(&asset.version);
        Ok((offer, asset))
    }

    pub fn apply_local(&self, file: &LocalFile, log: &Log<'_>) -> Result<()> {
        let _lock = self.lock()?;
        let db = self.db()?;
        let mut messages = Vec::new();
        self.reconcile_locked(&db, &mut messages)?;
        for message in messages {
            log(message);
        }
        let staging = tempfile::tempdir_in(&self.root)?;
        let name = file
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .context("Invalid filename")?;
        let id = if is_portable(file.format) {
            format!(
                "{:x}",
                sha2::Sha256::digest(file.path.as_os_str().as_encoded_bytes())
            )
        } else {
            staging
                .path()
                .file_name()
                .and_then(|name| name.to_str())
                .context("Invalid staging directory")?
                .to_owned()
        };
        let offer = Offer::new(Key::new(Backend::Local, id), name, "");
        self.install(
            &db,
            offer,
            InstallRequest {
                source: &file.path,
                format: file.format,
                executable: None,
                check: None,
                elevate: file.elevate,
            },
            log,
        )
    }

    pub fn removable(&self, key: &Key) -> bool {
        self.active_providers()
            .iter()
            .any(|provider| provider.backend == key.backend)
            || self
                .db()
                .and_then(|db| Self::receipt(&db, key))
                .ok()
                .flatten()
                .is_some_and(|receipt| !receipt.pending && !receipt.files.is_empty())
    }

    fn install(
        &self,
        db: &Connection,
        offer: Offer,
        request: InstallRequest<'_>,
        log: &Log<'_>,
    ) -> Result<()> {
        let previous = Self::receipt(db, &offer.key)?;
        let mut receipt = Receipt {
            offer,
            files: Vec::new(),
            check: request.check,
            path_dir: None,
            pending: true,
            expected_digest: None,
            previous: previous
                .as_ref()
                .filter(|receipt| !receipt.pending)
                .cloned()
                .map(Box::new),
            removing: false,
        };
        if matches!(request.format, Format::Binary | Format::AppImage) {
            let bin = self.bin.clone();
            let name = request
                .executable
                .or_else(|| request.source.file_name().and_then(|name| name.to_str()))
                .context("No executable name specified")?;
            let target = bin.join(payload::filename(name)?);
            let owns_target = previous
                .as_ref()
                .is_some_and(|previous| previous.files.contains(&target));
            anyhow::ensure!(
                fs::symlink_metadata(&target)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                    || owns_target,
                "{} already exists",
                target.display()
            );
            receipt.expected_digest = Some(hash_file(request.source)?);
            receipt.files.push(target.clone());
            receipt.check = Some(target);
            if cfg!(windows) {
                receipt.path_dir = Some(bin);
            }
        } else if matches!(request.format, Format::App | Format::Dmg) {
            let name = request
                .source
                .file_name()
                .and_then(|name| name.to_str())
                .context("Invalid app name")?;
            if request.format == Format::App {
                let applications = directories::UserDirs::new()
                    .context("No home directory")?
                    .home_dir()
                    .join("Applications");
                fs::create_dir_all(&applications)?;
                let target = applications.join(payload::filename(name)?);
                anyhow::ensure!(!target.exists(), "{} already exists", target.display());
                receipt.check = Some(target.clone());
                receipt.files.push(target);
            }
        }
        if receipt.check.is_some() || !receipt.files.is_empty() {
            Self::save(db, &receipt)?;
        } else {
            db.execute(
                "INSERT OR REPLACE INTO jobs VALUES (?1, 'Install')",
                [serde_json::to_string(&receipt.offer.key)?],
            )?;
        }
        let result = if let Some(target) = receipt.files.first() {
            install_payload(request.source, target, request.format, log)
        } else if request.format == Format::Dmg {
            payload::install_dmg(request.source, log).map(|target| {
                receipt.files.push(target.clone());
                receipt.check = Some(target);
            })
        } else {
            run_installer(request.source, request.format, request.elevate, log)
        };
        db.execute(
            "DELETE FROM jobs WHERE source = ?1",
            [serde_json::to_string(&receipt.offer.key)?],
        )?;
        if let Err(error) = result {
            if let Some(previous) = &previous {
                Self::save(db, previous)?;
            } else {
                Self::forget(db, &receipt.offer.key)?;
            }
            return Err(error);
        }
        if let Some(check) = &receipt.check {
            anyhow::ensure!(
                check.exists(),
                "Installer finished, but {} was not found",
                check.display()
            );
        }
        self.setup_path(&receipt, log)?;
        receipt.pending = false;
        receipt.previous = None;
        Self::save(db, &receipt)?;
        if receipt.files.is_empty() && receipt.check.is_none() {
            log("Installer completed. This is an execution record without an installed version or uninstall action.".into());
        }
        Ok(())
    }

    fn remove(&self, db: &Connection, key: &Key) -> Result<()> {
        let mut receipt =
            Self::receipt(db, key)?.context("Installation record no longer exists")?;
        anyhow::ensure!(
            !receipt.pending,
            "Finish the interrupted installation before removing it"
        );
        anyhow::ensure!(
            !receipt.files.is_empty(),
            "This installer supplied no uninstall action"
        );
        receipt.removing = true;
        Self::save(db, &receipt)?;
        self.remove_owned_files(db, &receipt)
    }

    fn remove_owned_files(&self, db: &Connection, receipt: &Receipt) -> Result<()> {
        for file in &receipt.files {
            match fs::symlink_metadata(file) {
                Ok(info) if info.is_dir() => fs::remove_dir_all(file)?,
                Ok(_) => fs::remove_file(file)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        #[cfg(windows)]
        if let Some(dir) = &receipt.path_dir {
            let shared = Self::receipts(db)?.iter().any(|other| {
                other.offer.key != receipt.offer.key
                    && other.path_dir.as_ref() == Some(dir)
                    && !other.removing
            });
            if !shared {
                windows::remove_path(dir, &self.root)?;
            }
        }
        Self::forget(db, &receipt.offer.key)
    }

    fn setup_path(&self, receipt: &Receipt, log: &Log<'_>) -> Result<()> {
        #[cfg(windows)]
        if let (Some(dir), Some(file)) = (&receipt.path_dir, &receipt.check) {
            if !file
                .file_name()
                .and_then(providers::executable)
                .is_some_and(|resolved| resolved == *file)
                && windows::add_path(dir, &self.root)?
            {
                log("Updated your user PATH. Open a new terminal to use the command.".into());
            }
        }
        if !cfg!(windows)
            && receipt
                .files
                .first()
                .is_some_and(|file| file.parent() == Some(self.bin.as_path()))
        {
            let bin = &self.bin;
            if !std::env::var_os("PATH")
                .is_some_and(|path| std::env::split_paths(&path).any(|part| part == *bin))
            {
                log(format!(
                    "Add {} to your shell PATH, or use the installed command by its full path.",
                    bin.display()
                ));
            }
        }
        Ok(())
    }

    fn receipts(db: &Connection) -> Result<Vec<Receipt>> {
        let mut stmt = db.prepare("SELECT receipt FROM receipts")?;
        stmt.query_map([], |row| row.get::<_, String>(0))?
            .map(|value| Ok(serde_json::from_str(&value?)?))
            .collect()
    }

    fn receipt(db: &Connection, key: &Key) -> Result<Option<Receipt>> {
        db.query_row(
            "SELECT receipt FROM receipts WHERE source = ?1",
            [serde_json::to_string(key)?],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
    }

    fn save(db: &Connection, receipt: &Receipt) -> Result<()> {
        db.execute("INSERT INTO receipts VALUES (?1, ?2) ON CONFLICT(source) DO UPDATE SET receipt=excluded.receipt",
            params![serde_json::to_string(&receipt.offer.key)?, serde_json::to_string(receipt)?])?;
        Ok(())
    }

    fn forget(db: &Connection, key: &Key) -> Result<()> {
        db.execute(
            "DELETE FROM receipts WHERE source = ?1",
            [serde_json::to_string(key)?],
        )?;
        Ok(())
    }

    fn reconcile(&self, db: &Connection, messages: &mut Vec<String>) -> Result<Vec<Receipt>> {
        let Ok(_lock) = self.lock() else {
            return Self::receipts(db);
        };
        self.reconcile_locked(db, messages)
    }

    fn reconcile_locked(
        &self,
        db: &Connection,
        messages: &mut Vec<String>,
    ) -> Result<Vec<Receipt>> {
        let mut query = db.prepare("SELECT source, operation FROM jobs")?;
        let interrupted = query
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (source, action) in interrupted {
            let key: Key = serde_json::from_str(&source)?;
            if let Some(provider) = self
                .active_providers()
                .into_iter()
                .find(|provider| provider.backend == key.backend)
            {
                let installed = match provider.installed() {
                    Ok(installed) => installed
                        .iter()
                        .any(|offer| offer.key.id == key.id && offer.key.scope == key.scope),
                    Err(error) => {
                        messages.push(format!(
                            "Could not verify the interrupted {action} for {} · {error:#}",
                            key.id
                        ));
                        continue;
                    }
                };
                messages.push(format!(
                    "{action} for {} was interrupted. The provider currently reports it {}.",
                    key.id,
                    if installed { "installed" } else { "absent" }
                ));
            } else {
                messages.push(format!("{action} was interrupted. Check the installer's outcome before running it again."));
            }
            db.execute("DELETE FROM jobs WHERE source = ?1", [source])?;
        }
        let mut receipts = Self::receipts(db)?;
        receipts.retain_mut(|receipt| {
            if receipt.removing {
                if let Err(error) = self.remove_owned_files(db, receipt) {
                    messages.push(format!(
                        "{} has an unfinished uninstall · {error:#}",
                        receipt.offer.name
                    ));
                    return true;
                }
                return false;
            }
            if !receipt.pending {
                return true;
            }
            let verified = |receipt: &Receipt| {
                receipt.check.as_ref().is_some_and(|path| {
                    path.exists()
                        && receipt.expected_digest.as_ref().is_none_or(|digest| {
                            hash_file(path).is_ok_and(|actual| actual == *digest)
                        })
                })
            };
            if verified(receipt) {
                let mut completed = receipt.clone();
                completed.pending = false;
                completed.previous = None;
                match self
                    .setup_path(&completed, &|_| {})
                    .and_then(|()| Self::save(db, &completed))
                {
                    Ok(()) => *receipt = completed,
                    Err(error) => messages.push(format!(
                        "Could not finish installing {} · {error:#}",
                        receipt.offer.name
                    )),
                }
            } else if let Some(previous) = receipt
                .previous
                .as_ref()
                .filter(|previous| verified(previous))
            {
                let restored = (**previous).clone();
                match Self::save(db, &restored) {
                    Ok(()) => {
                        messages.push(format!(
                            "{} kept its previous version after an interrupted update.",
                            restored.offer.name
                        ));
                        *receipt = restored;
                    }
                    Err(error) => messages.push(format!(
                        "Could not restore the record for {} · {error:#}",
                        receipt.offer.name
                    )),
                }
            } else {
                messages.push(format!(
                    "{} has an unfinished install. Review or retry its original source.",
                    receipt.offer.name
                ));
            }
            true
        });
        Ok(receipts)
    }
}

use sha2::Digest;

struct InstallRequest<'a> {
    source: &'a Path,
    format: Format,
    executable: Option<&'a str>,
    check: Option<PathBuf>,
    elevate: bool,
}

fn is_newer(candidate: &str, installed: &str) -> bool {
    let numeric = |version: &str| {
        version
            .trim_start_matches('v')
            .split('.')
            .map(str::parse::<u64>)
            .collect::<std::result::Result<Vec<_>, _>>()
            .ok()
    };
    matches!((numeric(candidate), numeric(installed)), (Some(new), Some(old)) if new > old)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sandbox() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            catalog: Catalog,
            providers: vec![],
            root: dir.path().to_path_buf(),
            bin: dir.path().join("bin"),
            releases: release::Releases::default(),
            appimages: None,
        };
        (dir, store)
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn details_include_linked_publisher_releases_outside_the_original_search() {
        let (_dir, store) = sandbox();
        store.releases.seed(Publisher::Neovim, "0.12.0");
        let results = store.search("neovim");
        assert_eq!(results.products[0].preferred().version, "0.12.0");
        let offer = Offer::new(Key::new(Backend::Pacman, "neovim"), "neovim", "1");
        let mut products = store.catalog.products([offer]);
        let detail = store.details(products.pop().unwrap(), false);
        assert_eq!(detail.offers.len(), 2);
        assert!(
            detail
                .offers
                .iter()
                .any(|offer| offer.key == Key::new(Backend::AppImage, "neovim")
                    && offer.version == "0.12.0")
        );
    }

    #[test]
    fn portable_install_is_recorded_can_be_replaced_and_can_be_removed() {
        let (dir, store) = sandbox();
        let source = dir.path().join("demo");
        fs::write(&source, b"first version").unwrap();
        let file = LocalFile::open(source.clone(), true, false).unwrap();
        store.apply_local(&file, &|_| {}).unwrap();
        let destination = store.bin.join("demo");
        assert_eq!(fs::read(&destination).unwrap(), b"first version");

        fs::write(source, b"second version").unwrap();
        store.apply_local(&file, &|_| {}).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"second version");
        let records = store.inventory(false);
        assert_eq!(records.products.len(), 1);
        let key = &records.products[0].preferred().key;
        assert!(store.removable(key));
        store.apply(key, Operation::Remove, &|_| {}).unwrap();
        assert!(!destination.exists());
        assert!(store.inventory(false).products.is_empty());
    }

    #[test]
    fn an_interrupted_portable_update_restores_the_previous_receipt() {
        let (dir, store) = sandbox();
        let source = dir.path().join("app");
        fs::write(&source, b"old payload").unwrap();
        store
            .apply_local(&LocalFile::open(source, true, false).unwrap(), &|_| {})
            .unwrap();
        let db = store.db().unwrap();
        let mut previous = Store::receipts(&db).unwrap().pop().unwrap();
        previous.offer.version = "1.0".into();
        let mut pending = previous.clone();
        pending.previous = Some(Box::new(previous));
        pending.offer.version = "2.0".into();
        pending.expected_digest = Some("new payload digest".into());
        pending.pending = true;
        Store::save(&db, &pending).unwrap();

        let records = store.inventory(false);
        assert_eq!(records.products[0].preferred().version, "1.0");
        assert_eq!(fs::read(store.bin.join("app")).unwrap(), b"old payload");
        assert!(
            records
                .messages
                .iter()
                .any(|message| message.contains("previous version"))
        );
    }

    #[test]
    fn a_one_off_script_records_execution_without_an_uninstaller() {
        let (dir, store) = sandbox();
        let path = dir.path().join("install.sh");
        fs::write(&path, b"printf installed > marker").unwrap();
        store
            .apply_local(&LocalFile::open(path, false, false).unwrap(), &|_| {})
            .unwrap();
        assert_eq!(fs::read(dir.path().join("marker")).unwrap(), b"installed");
        let installed = store.inventory(false);
        assert_eq!(installed.products.len(), 1);
        assert!(!store.removable(&installed.products[0].preferred().key));
    }
}
