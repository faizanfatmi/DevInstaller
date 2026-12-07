mod appstream;
mod classification;
mod desktop;
mod linux;
#[cfg(target_os = "linux")]
mod packagekit;

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output, Stdio},
};

use anyhow::{Context, Result, bail};

use crate::catalog::{Backend, Key, Offer};

pub(crate) use appstream::populate_desktop_metadata;
pub(crate) use classification::classify;

pub trait Provider: Send + Sync {
    fn label(&self) -> &'static str;
    fn search(&self, query: &str) -> Result<Vec<Offer>>;
    fn installed(&self) -> Result<Vec<Offer>>;
    fn updates(&self) -> Result<Vec<Update>>;
    fn apply(&self, key: &Key, operation: Operation, log: &Log<'_>) -> Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Install,
    Update,
    Remove,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Install => "Install",
            Self::Update => "Update",
            Self::Remove => "Uninstall",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Update {
    pub installed: Offer,
    pub available: String,
}

pub type Log<'a> = dyn Fn(String) + Send + Sync + 'a;

#[derive(Clone)]
pub struct SystemProvider {
    pub backend: Backend,
    program: PathBuf,
}

impl SystemProvider {
    pub(crate) fn detect(backend: Backend, name: &str) -> Option<Self> {
        executable(name).map(|program| Self { backend, program })
    }

    pub(crate) fn command(&self) -> Command {
        command(&self.program)
    }
}

pub fn detect() -> Vec<SystemProvider> {
    let mut providers = Vec::new();
    if cfg!(target_os = "linux") {
        if let Some(native) = linux::detect() {
            providers.push(native);
        }
        providers.extend(SystemProvider::detect(Backend::Flatpak, "flatpak"));
    } else if cfg!(target_os = "windows") {
        providers.extend(SystemProvider::detect(Backend::WinGet, "winget.exe"));
        providers.extend(SystemProvider::detect(Backend::Chocolatey, "choco.exe"));
    } else if cfg!(target_os = "macos") {
        let brew = SystemProvider::detect(Backend::Homebrew, "brew").or_else(|| {
            ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
                .into_iter()
                .find(|path| Path::new(path).is_file())
                .map(|program| SystemProvider {
                    backend: Backend::Homebrew,
                    program: program.into(),
                })
        });
        providers.extend(brew);
    }
    providers
}

impl Provider for SystemProvider {
    fn label(&self) -> &'static str {
        self.backend.label()
    }

    fn search(&self, query: &str) -> Result<Vec<Offer>> {
        let mut offers = if self.backend <= Backend::Zypper {
            let mut offers = self.linux_search(query)?;
            appstream::enrich(self, query, &mut offers);
            offers
        } else {
            self.desktop_search(query)?
        };
        for offer in &mut offers {
            classification::classify(offer, "");
        }
        Ok(offers)
    }

    fn installed(&self) -> Result<Vec<Offer>> {
        let mut offers = if self.backend <= Backend::Zypper {
            self.linux_installed()?
        } else {
            self.desktop_installed()?
        };
        for offer in &mut offers {
            classification::classify(offer, "");
        }
        Ok(offers)
    }

    fn updates(&self) -> Result<Vec<Update>> {
        if self.backend <= Backend::Zypper {
            self.linux_updates()
        } else {
            self.desktop_updates()
        }
    }

    fn apply(&self, key: &Key, operation: Operation, log: &Log<'_>) -> Result<()> {
        anyhow::ensure!(key.backend == self.backend, "Source has changed");
        validate_id(&key.id)?;
        #[cfg(target_os = "linux")]
        if self.backend == Backend::PackageKit {
            return packagekit::apply(key, operation, log);
        }
        let mut cmd = if self.backend <= Backend::Zypper {
            self.linux_command(key, operation)?
        } else {
            self.desktop_command(key, operation)?
        };
        run(&mut cmd, log)
    }
}

pub(crate) fn validate_id(id: &str) -> Result<()> {
    anyhow::ensure!(
        !id.is_empty()
            && !id.starts_with('-')
            && id
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b".+_@:/~-".contains(&ch))
            && !id.split('/').any(|part| part == ".."),
        "Invalid package identifier"
    );
    Ok(())
}

pub fn executable(name: impl AsRef<Path>) -> Option<PathBuf> {
    let name = name.as_ref();
    if name.is_absolute() {
        return name.is_file().then(|| name.to_path_buf());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

pub(crate) fn command(path: impl AsRef<Path>) -> Command {
    let mut cmd = Command::new(path.as_ref());
    cmd.env("LC_ALL", "C").env("LANG", "C").env("NO_COLOR", "1");
    if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some() {
        cmd.env_remove("LD_LIBRARY_PATH");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

pub(crate) fn read(cmd: &mut Command, allowed: &[i32]) -> Result<String> {
    let Output {
        status,
        stdout,
        stderr,
    } = cmd
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("Could not start {:?}", cmd.get_program()))?;
    if status.success() || status.code().is_some_and(|code| allowed.contains(&code)) {
        return Ok(String::from_utf8_lossy(&stdout).into_owned());
    }
    let diagnostic = String::from_utf8_lossy(if stderr.is_empty() { &stdout } else { &stderr });
    bail!(
        "{:?} exited with {status}: {}",
        cmd.get_program(),
        diagnostic.trim()
    );
}

pub(crate) fn run(cmd: &mut Command, log: &Log<'_>) -> Result<()> {
    let status = stream(cmd, log)?;
    if status.success() {
        return Ok(());
    }
    if cfg!(windows) && matches!(status.code(), Some(1641 | 3010)) {
        log("Operation completed. Restart Windows to finish.".to_owned());
        return Ok(());
    }
    bail!("{:?} exited with {status}", cmd.get_program())
}

pub(crate) fn stream(cmd: &mut Command, log: &Log<'_>) -> Result<ExitStatus> {
    let mut process = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Could not start {:?}", cmd.get_program()))?;
    let stdout = process.stdout.take().context("Could not capture stdout")?;
    let stderr = process.stderr.take().context("Could not capture stderr")?;
    let status = std::thread::scope(|scope| {
        let pipe = |reader: &mut dyn BufRead| {
            let mut bytes = Vec::new();
            while reader
                .read_until(b'\n', &mut bytes)
                .is_ok_and(|count| count > 0)
            {
                log(String::from_utf8_lossy(&bytes).trim().to_owned());
                bytes.clear();
            }
        };
        scope.spawn(move || pipe(&mut BufReader::new(stdout)));
        scope.spawn(move || pipe(&mut BufReader::new(stderr)));
        process.wait()
    })?;
    Ok(status)
}
