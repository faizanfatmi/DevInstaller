mod payload;
#[cfg(windows)]
pub(crate) mod windows;

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{Backend, Catalog, Format, Key, Offer, Product},
    providers::{self, Log, Operation, Provider, SystemProvider, Update},
};
use payload::{download, hash_file, install_payload, is_portable, run_installer};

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
}

#[derive(Clone, Debug)]
pub struct LocalFile {
    pub path: PathBuf,
    pub format: Format,
    pub elevate: bool,
}

impl LocalFile {
    pub fn open(path: PathBuf, portable: bool, elevate: bool) -> Result<Self> {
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
            Format::Sh => "/bin/sh",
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
}

impl Store {
    pub fn open() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("io", "DevInstaller", "DevInstaller")
            .context("Could not locate your application data directory")?;
        let store = Self {
            catalog: Catalog::bundled()?,
            providers: providers::detect(),
            root: dirs.data_local_dir().to_path_buf(),
        };
        fs::create_dir_all(&store.root)?;
        store.db()?;
        Ok(store)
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

    fn lock(&self) -> Result<File> {
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("transactions.lock"))?;
        lock.try_lock()
            .context("Another DevInstaller transaction is active")?;
        Ok(lock)
    }

    pub fn search(&self, query: &str) -> Snapshot {
        let mut result = Snapshot::default();
        let mut offers: Vec<_> = self
            .catalog
            .recipes()
            .filter(|recipe| recipe.offer.matches(query))
            .map(|recipe| recipe.offer.clone())
            .collect();
        // Explore starts with useful examples. All provider results are accessible
        // through search, without enumerating every system package at startup.
        let terms = if query.is_empty() {
            vec!["vlc", "gimp", "jq", "neovim"]
        } else {
            vec![query]
        };
        std::thread::scope(|scope| {
            let requests: Vec<_> = self
                .providers
                .iter()
                .map(|provider| {
                    let terms = &terms;
                    (
                        provider.label(),
                        scope.spawn(move || {
                            let mut offers = Vec::new();
                            for term in terms {
                                offers.extend(provider.search(term)?);
                            }
                            Ok::<_, anyhow::Error>(offers)
                        }),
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
        });
        result.products = self.catalog.products(offers);
        result.products.sort_by_cached_key(|product| {
            let offer = product.preferred();
            let q = query.to_lowercase();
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
        result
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
                    if !receipt.pending && receipt.check.as_ref().is_none_or(|file| file.exists()) {
                        if include_updates
                            && let Some(recipe) = self
                                .catalog
                                .recipes()
                                .find(|recipe| recipe.offer.key == receipt.offer.key)
                            && is_newer(&recipe.offer.version, &receipt.offer.version)
                        {
                            snapshot.updates.push(Update {
                                installed: receipt.offer.clone(),
                                available: recipe.offer.version.clone(),
                            });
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
                .providers
                .iter()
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
        if let Some(provider) = self
            .providers
            .iter()
            .find(|provider| provider.backend == key.backend)
        {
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
            return self.remove(&db, key, log);
        }
        let recipe = self
            .catalog
            .recipes()
            .find(|recipe| recipe.offer.key == *key)
            .context("This installation recipe is unavailable")?;
        let staging = tempfile::tempdir_in(&self.root)?;
        let payload = download(
            &recipe.url,
            &recipe.sha256,
            recipe.format,
            staging.path(),
            log,
        )?;
        self.install(
            &db,
            recipe.offer.clone(),
            InstallRequest {
                source: &payload,
                format: recipe.format,
                executable: recipe.executable.as_deref(),
                check: recipe.check.clone(),
                elevate: recipe.elevate,
            },
            log,
        )
    }

    pub fn apply_local(&self, file: &LocalFile, log: &Log<'_>) -> Result<()> {
        let _lock = self.lock()?;
        let db = self.db()?;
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
        self.providers
            .iter()
            .any(|provider| provider.backend == key.backend)
            || self
                .db()
                .and_then(|db| Self::receipt(&db, key))
                .ok()
                .flatten()
                .is_some_and(|receipt| {
                    !receipt.pending
                        && (!receipt.files.is_empty()
                            || self
                                .catalog
                                .recipes()
                                .any(|recipe| recipe.offer.key == *key && recipe.remove.is_some()))
                })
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
        };
        if matches!(request.format, Format::Binary | Format::AppImage) {
            let bin = self.bin_dir()?;
            let name = request
                .executable
                .or_else(|| request.source.file_name().and_then(|name| name.to_str()))
                .context("No executable name specified")?;
            let target = bin.join(payload::filename(name)?);
            let owns_target = previous
                .as_ref()
                .is_some_and(|previous| previous.files.contains(&target));
            anyhow::ensure!(
                !target.exists() || owns_target,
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
        receipt.pending = false;
        Self::save(db, &receipt)?;
        self.setup_path(&receipt, log)?;
        if receipt.files.is_empty() && receipt.check.is_none() {
            log("Installer completed. This is an execution record without an installed version or uninstall action.".into());
        }
        Ok(())
    }

    fn remove(&self, db: &Connection, key: &Key, log: &Log<'_>) -> Result<()> {
        let receipt = Self::receipt(db, key)?.context("Installation record no longer exists")?;
        if receipt.files.is_empty() {
            let recipe = self
                .catalog
                .recipes()
                .find(|recipe| recipe.offer.key == *key)
                .context("This installer supplied no uninstall action")?;
            let action = recipe
                .remove
                .as_ref()
                .context("This installer supplied no uninstall action")?;
            let staging = tempfile::tempdir_in(&self.root)?;
            let file = download(
                &action.url,
                &action.sha256,
                action.format,
                staging.path(),
                log,
            )?;
            run_installer(&file, action.format, recipe.elevate, log)?;
            if let Some(check) = &receipt.check {
                anyhow::ensure!(
                    !check.exists(),
                    "Uninstaller finished, but {} remains",
                    check.display()
                );
            }
        }
        for file in &receipt.files {
            if file.is_dir() {
                fs::remove_dir_all(file)?;
            } else if file.exists() {
                fs::remove_file(file)?;
            }
        }
        #[cfg(windows)]
        if let Some(dir) = &receipt.path_dir {
            let shared = Self::receipts(db)?
                .iter()
                .any(|other| other.offer.key != *key && other.path_dir.as_ref() == Some(dir));
            if !shared {
                windows::remove_path(dir, &self.root)?;
            }
        }
        Self::forget(db, key)
    }

    fn bin_dir(&self) -> Result<PathBuf> {
        if cfg!(windows) {
            return Ok(self.root.join("bin"));
        }
        let dirs = directories::BaseDirs::new().context("No home directory")?;
        let bin = dirs
            .executable_dir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dirs.home_dir().join(".local/bin"));
        Ok(bin)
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
                .is_some_and(|file| file.parent() == self.bin_dir().ok().as_deref())
        {
            let bin = self.bin_dir()?;
            if !std::env::var_os("PATH")
                .is_some_and(|path| std::env::split_paths(&path).any(|part| part == bin))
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
                .providers
                .iter()
                .find(|provider| provider.backend == key.backend)
            {
                let installed = provider
                    .installed()?
                    .iter()
                    .any(|offer| offer.key.id == key.id);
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
        for receipt in &mut receipts {
            if receipt.pending
                && receipt.check.as_ref().is_some_and(|path| {
                    path.exists()
                        && receipt.expected_digest.as_ref().is_none_or(|digest| {
                            hash_file(path).is_ok_and(|actual| actual == *digest)
                        })
                })
            {
                receipt.pending = false;
                self.setup_path(receipt, &|_| {})?;
                Self::save(db, receipt)?;
            } else if receipt.pending {
                messages.push(format!(
                    "{} has an unfinished install. Review or retry its original source.",
                    receipt.offer.name
                ));
            }
        }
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
