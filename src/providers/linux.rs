use std::{collections::BTreeMap, path::Path, process::Command};

use anyhow::{Context, Result, bail};

use super::{Operation, SystemProvider, Update, command, executable, read};
use crate::catalog::{Backend, Key, Offer};

pub(super) fn detect() -> Option<SystemProvider> {
    let distro = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let family = distro
        .lines()
        .filter_map(|line| {
            line.strip_prefix("ID=")
                .or_else(|| line.strip_prefix("ID_LIKE="))
        })
        .flat_map(|value| value.trim_matches('"').split_whitespace())
        .collect::<Vec<_>>();
    let preferred = [
        (Backend::Apt, "apt-get", &["debian", "ubuntu"][..]),
        (Backend::Dnf, "dnf", &["fedora", "rhel", "centos"][..]),
        (
            Backend::Pacman,
            "pacman",
            &["arch", "archlinux", "manjaro"][..],
        ),
        (
            Backend::Zypper,
            "zypper",
            &["suse", "opensuse", "opensuse-tumbleweed", "opensuse-leap"][..],
        ),
    ];
    let native = preferred
        .into_iter()
        .filter(|(_, _, ids)| ids.iter().any(|id| family.contains(id)))
        .find_map(|(backend, name, _)| SystemProvider::detect(backend, name));
    // Prefer the distribution's CLI when present. Fall back to PackageKit only
    // when its daemon reports that it can perform the complete package lifecycle.
    native.or_else(|| {
        let provider = SystemProvider::detect(Backend::PackageKit, "pkcon")?;
        let roles = read(provider.command().arg("get-roles"), &[])
            .ok()?
            .to_lowercase();
        [
            "search-name",
            "get-packages",
            "get-updates",
            "install-packages",
            "update-packages",
            "remove-packages",
        ]
        .iter()
        .all(|role| roles.contains(role))
        .then_some(provider)
    })
}

impl SystemProvider {
    pub(super) fn linux_search(&self, query: &str) -> Result<Vec<Offer>> {
        let backend = self.backend;
        Ok(match backend {
            Backend::Apt => {
                let query = regex_literal(query);
                let output = read(
                    command("apt-cache").args(["search", "--names-only", "--", &query]),
                    &[],
                )?;
                output
                    .lines()
                    .filter_map(|line| {
                        let (id, summary) = line.split_once(" - ")?;
                        let mut offer = named(backend, id, "");
                        offer.summary = summary.to_owned();
                        Some(offer)
                    })
                    .collect()
            }
            Backend::Pacman => {
                let output = read(
                    self.command().args(["-Ss", "--", &regex_literal(query)]),
                    &[1],
                )?;
                let lines: Vec<_> = output.lines().collect();
                lines
                    .chunks_exact(2)
                    .filter_map(|pair| {
                        let mut fields = pair[0].split_whitespace();
                        let (_, id) = fields.next()?.split_once('/')?;
                        let mut offer = named(backend, id, fields.next()?);
                        offer.summary = pair[1].trim().to_owned();
                        Some(offer)
                    })
                    .collect()
            }
            Backend::Dnf => {
                let pattern = if query.is_empty() {
                    "*".into()
                } else {
                    format!("*{}*", glob_literal(query))
                };
                let output = read(
                    self.command().args([
                        "-q",
                        "repoquery",
                        "--available",
                        "--latest-limit=1",
                        "--queryformat",
                        "%{name}.%{arch}\t%{version}-%{release}\t%{summary}",
                        "--",
                        &pattern,
                    ]),
                    &[],
                )?;
                tabular(backend, &output)
            }
            Backend::Zypper => {
                let output = read(
                    self.command().args([
                        "--non-interactive",
                        "--xmlout",
                        "search",
                        "-s",
                        "--type",
                        "package",
                        "--",
                        query,
                    ]),
                    &[104],
                )?;
                zypper(&output, backend, false)?
            }
            Backend::PackageKit => {
                let mut cmd = self.command();
                cmd.args(["--plain", "--filter", "~installed"]);
                if query.is_empty() {
                    cmd.arg("get-packages");
                } else {
                    cmd.args(["search", "name", query]);
                }
                packagekit(&read(&mut cmd, &[5])?)
            }
            _ => bail!("Unsupported native provider"),
        })
    }

    pub(super) fn linux_installed(&self) -> Result<Vec<Offer>> {
        let backend = self.backend;
        Ok(match backend {
            Backend::Apt => {
                let output = read(
                    command("dpkg-query").args([
                        "-W",
                        "-f=${db:Status-Abbrev}\t${binary:Package}\t${Version}\n",
                    ]),
                    &[],
                )?;
                output
                    .lines()
                    .filter_map(|line| {
                        let (status, fields) = line.split_once('\t')?;
                        if !status.starts_with("ii") {
                            return None;
                        }
                        let (id, version) = fields.split_once('\t')?;
                        Some(named(backend, id, version))
                    })
                    .collect()
            }
            Backend::Dnf => tabular(
                backend,
                &read(
                    command("rpm").args([
                        "-qa",
                        "--qf",
                        "%{NAME}.%{ARCH}\t%{VERSION}-%{RELEASE}\n",
                    ]),
                    &[],
                )?,
            ),
            Backend::Pacman => read(self.command().arg("-Q"), &[])?
                .lines()
                .filter_map(|line| {
                    let (id, version) = line.split_once(' ')?;
                    Some(named(backend, id, version))
                })
                .collect(),
            Backend::Zypper => tabular(
                backend,
                &read(
                    command("rpm").args([
                        "-qa",
                        "--qf",
                        "%{NAME}.%{ARCH}\t%{VERSION}-%{RELEASE}\n",
                    ]),
                    &[],
                )?,
            ),
            Backend::PackageKit => packagekit(&read(
                self.command()
                    .args(["--plain", "--filter", "installed", "get-packages"]),
                &[5],
            )?),
            _ => bail!("Unsupported native provider"),
        })
    }

    pub(super) fn linux_updates(&self) -> Result<Vec<Update>> {
        let backend = self.backend;
        let candidates = match backend {
            Backend::Apt => {
                let text = read(command("apt").args(["list", "--upgradable"]), &[])?;
                text.lines()
                    .filter_map(|line| {
                        let (id, details) = line.split_once('/')?;
                        let mut fields = details.split_whitespace();
                        fields.next()?;
                        Some(named(backend, id, fields.next()?))
                    })
                    .collect()
            }
            Backend::Dnf => tabular(
                backend,
                &read(
                    self.command().args([
                        "-q",
                        "repoquery",
                        "--upgrades",
                        "--latest-limit=1",
                        "--queryformat",
                        "%{name}.%{arch}\t%{version}-%{release}",
                    ]),
                    &[],
                )?,
            ),
            Backend::Pacman => {
                let text = if let Some(path) = executable("checkupdates") {
                    read(&mut command(path), &[2])?
                } else {
                    read(self.command().arg("-Qu"), &[1])?
                };
                text.lines()
                    .filter_map(|line| {
                        let (before, available) = line.split_once(" -> ")?;
                        let (id, _) = before.split_once(' ')?;
                        Some(named(backend, id, available.trim()))
                    })
                    .collect()
            }
            Backend::Zypper => zypper(
                &read(
                    self.command()
                        .args(["--non-interactive", "--xmlout", "list-updates"]),
                    &[100, 101],
                )?,
                backend,
                true,
            )?,
            Backend::PackageKit => packagekit(&read(
                self.command().args(["--plain", "get-updates"]),
                &[5],
            )?),
            _ => bail!("Unsupported native provider"),
        };
        let installed: BTreeMap<_, _> = self
            .linux_installed()?
            .into_iter()
            .map(|offer| (offer.key.id.clone(), offer))
            .collect();
        Ok(candidates
            .into_iter()
            .filter_map(|candidate| {
                let mut installed = installed.get(&candidate.key.id)?.clone();
                if backend == Backend::PackageKit {
                    installed.key.origin = candidate.key.origin;
                }
                Some(Update {
                    installed,
                    available: candidate.version,
                })
            })
            .collect())
    }

    pub(super) fn linux_command(&self, key: &Key, op: Operation) -> Result<Command> {
        use Backend::*;
        use Operation::*;
        let id = &key.id;
        if self.backend == PackageKit {
            let action = match op {
                Install => "install",
                Update => "update",
                Remove => "remove",
            };
            // pkcon treats a package name as a filter. install/update/remove
            // resolve against its own database and perform authorization via polkit.
            return Ok(with_args(
                self.command(),
                &["--plain", "--noninteractive", action, id],
            ));
        }
        let tool = self.program.canonicalize()?;
        anyhow::ensure!(
            tool.starts_with(Path::new("/usr/bin")) || tool.starts_with(Path::new("/usr/sbin")),
            "System package manager must be installed in /usr/bin or /usr/sbin"
        );
        let privilege = ["/usr/bin/pkexec", "/usr/lib/polkit-1/pkexec"]
            .into_iter()
            .find(|path| Path::new(path).is_file())
            .context("Install a graphical polkit agent and pkexec to manage system packages")?;
        let mut cmd = command(privilege);
        cmd.arg(tool);
        let args: &[&str] = match (self.backend, op) {
            (Apt, Install) => &["-y", "install", "--", id],
            (Apt, Update) => &["-y", "install", "--only-upgrade", "--", id],
            (Apt, Remove) => &["-y", "remove", "--", id],
            (Dnf, Install) => &["-y", "install", "--", id],
            (Dnf, Update) => &["-y", "upgrade", "--", id],
            (Dnf, Remove) => &["-y", "remove", "--", id],
            (Pacman, Install) => &["-S", "--needed", "--noconfirm", "--", id],
            // A partial upgrade on Arch can break dependencies.
            (Pacman, Update) => &["-Syu", "--noconfirm"],
            (Pacman, Remove) => &["-R", "--noconfirm", "--", id],
            (Zypper, Install) => &["--non-interactive", "install", "--", id],
            (Zypper, Update) => &["--non-interactive", "update", "--", id],
            (Zypper, Remove) => &["--non-interactive", "remove", "--", id],
            _ => bail!("Unsupported native provider"),
        };
        Ok(with_args(cmd, args))
    }
}

fn with_args(mut cmd: Command, args: &[&str]) -> Command {
    cmd.args(args);
    cmd
}

fn named(backend: Backend, id: &str, version: &str) -> Offer {
    Offer::new(Key::new(backend, id), id, version)
}

fn tabular(backend: Backend, output: &str) -> Vec<Offer> {
    output
        .lines()
        .filter_map(|line| {
            let mut columns = line.splitn(3, '\t');
            let id = columns.next()?;
            let mut offer = named(backend, id, columns.next()?);
            offer.summary = columns.next().unwrap_or_default().to_owned();
            Some(offer)
        })
        .collect()
}

fn packagekit(output: &str) -> Vec<Offer> {
    output
        .lines()
        .filter_map(|line| {
            let (_, remainder) = line.trim().split_once(char::is_whitespace)?;
            let text = remainder.trim();
            if text.ends_with(')') {
                let (package, repo) = text.rsplit_once(" (")?;
                let (id, details) = package.split_once('-')?;
                let version = details
                    .rsplit_once('.')
                    .map_or(details, |(version, _)| version);
                let mut offer = named(Backend::PackageKit, id, version);
                offer.key.origin = repo.trim_end_matches(')').to_owned();
                return Some(offer);
            }
            let mut id = text.split_whitespace().next()?.split(';');
            let package = id.next()?;
            let version = id.next()?;
            id.next()?;
            let mut offer = named(Backend::PackageKit, package, version);
            offer.key.origin = id.next().unwrap_or_default().to_owned();
            Some(offer)
        })
        .collect()
}

fn zypper(output: &str, backend: Backend, updates: bool) -> Result<Vec<Offer>> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_str(output);
    let mut offers = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(element) | Event::Empty(element)
                if (updates && element.name().as_ref() == b"update")
                    || (!updates && element.name().as_ref() == b"solvable") =>
            {
                let attributes: BTreeMap<_, _> = element
                    .attributes()
                    .filter_map(Result::ok)
                    .map(|attr| {
                        (
                            attr.key.as_ref().to_vec(),
                            String::from_utf8_lossy(&attr.value).into_owned(),
                        )
                    })
                    .collect();
                if let (Some(id), Some(version)) = (
                    attributes.get(b"name".as_slice()),
                    attributes.get(if updates {
                        b"edition".as_slice()
                    } else {
                        b"edition".as_slice()
                    }),
                ) {
                    let id = attributes
                        .get(b"arch".as_slice())
                        .map_or_else(|| id.clone(), |arch| format!("{id}.{arch}"));
                    offers.push(named(backend, &id, version));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(offers)
}

fn regex_literal(query: &str) -> String {
    if query.is_empty() {
        return ".".to_owned();
    }
    query
        .chars()
        .flat_map(|ch| {
            let escape = "^$.*+?()[]{}|\\".contains(ch).then_some('\\');
            escape.into_iter().chain([ch])
        })
        .collect()
}

fn glob_literal(query: &str) -> String {
    query
        .chars()
        .flat_map(|ch| {
            let escape = "*?[]\\".contains(ch).then_some('\\');
            escape.into_iter().chain([ch])
        })
        .collect()
}
