use std::{collections::BTreeMap, process::Command};

use anyhow::{Result, bail};
use serde_json::Value;

use super::{Operation, SystemProvider, Update, read, validate_id};
use crate::catalog::{Backend, Key, Kind, Offer};

impl SystemProvider {
    pub(super) fn desktop_search(&self, query: &str) -> Result<Vec<Offer>> {
        Ok(match self.backend {
            Backend::Flatpak => self
                .flatpak(false, false)?
                .into_iter()
                .filter(|offer| offer.matches(query))
                .collect(),
            Backend::Homebrew => {
                let mut offers = Vec::new();
                for (flag, origin, kind) in [
                    ("--formula", "Formula", Kind::Package),
                    ("--cask", "Cask", Kind::Desktop),
                ] {
                    let mut cmd = self.command();
                    cmd.args(["search", flag, "--"]);
                    if !query.is_empty() {
                        cmd.arg(query);
                    }
                    let output = read(&mut cmd, &[1])?;
                    for id in output
                        .split_whitespace()
                        .filter(|id| validate_id(id).is_ok())
                    {
                        let mut offer = named(Backend::Homebrew, id, id, "");
                        offer.key.origin = origin.into();
                        offer.kind = kind;
                        offers.push(offer);
                    }
                }
                offers
            }
            Backend::WinGet => {
                let output = self.winget(&["search", "--query", query, "--source", "winget"])?;
                winget_rows(&output)
                    .into_iter()
                    .filter_map(|fields| {
                        let [name, id, version, ..] = fields.as_slice() else {
                            return None;
                        };
                        let mut offer = named(Backend::WinGet, id, name, version);
                        if fields.len() >= 5 {
                            offer.key.origin = fields[4].clone();
                        }
                        Some(offer)
                    })
                    .collect()
            }
            Backend::Chocolatey => self.chocolatey_search(query)?,
            _ => bail!("Unsupported software provider"),
        })
    }

    fn chocolatey_search(&self, query: &str) -> Result<Vec<Offer>> {
        const PAGE_SIZE: usize = 500;
        let mut offers = BTreeMap::new();
        for page in 0.. {
            let mut command = self.command();
            command
                .args(["search", "--limit-output"])
                .arg(format!("--page-size={PAGE_SIZE}"))
                .arg(format!("--page={page}"));
            if !query.is_empty() {
                command.args(["--", query]);
            }
            let results = chocolatey_rows(&read(&mut command, &[2])?);
            let count = results.len();
            let seen = offers.len();
            offers.extend(results.into_iter().map(|offer| (offer.key.clone(), offer)));
            if count < PAGE_SIZE || seen == offers.len() {
                break;
            }
        }
        Ok(offers.into_values().collect())
    }

    pub(super) fn desktop_installed(&self) -> Result<Vec<Offer>> {
        Ok(match self.backend {
            Backend::Flatpak => self.flatpak(true, false)?,
            Backend::Homebrew => {
                let mut offers = Vec::new();
                for (flag, origin) in [("--formula", "Formula"), ("--cask", "Cask")] {
                    let text = read(self.command().args(["list", "--versions", flag]), &[])?;
                    for line in text.lines() {
                        let mut fields = line.split_whitespace();
                        if let (Some(id), Some(version)) = (fields.next(), fields.last()) {
                            let mut offer = named(Backend::Homebrew, id, id, version);
                            offer.key.origin = origin.to_owned();
                            offers.push(offer);
                        }
                    }
                }
                offers
            }
            Backend::WinGet => self
                .winget_installed(false)?
                .into_iter()
                .map(|(offer, _)| offer)
                .collect(),
            Backend::Chocolatey => chocolatey_rows(&read(
                self.command().args(["list", "--limit-output"]),
                &[2],
            )?),
            _ => bail!("Unsupported software provider"),
        })
    }

    pub(super) fn desktop_updates(&self) -> Result<Vec<Update>> {
        Ok(match self.backend {
            Backend::Flatpak => {
                let installed: BTreeMap<_, _> = self
                    .flatpak(true, false)?
                    .into_iter()
                    .map(|offer| (offer.key.clone(), offer))
                    .collect();
                self.flatpak(false, true)?
                    .into_iter()
                    .filter_map(|offer| {
                        let available = if offer.version.is_empty() {
                            "New commit".into()
                        } else {
                            offer.version
                        };
                        Some(Update {
                            installed: installed.get(&offer.key)?.clone(),
                            available,
                        })
                    })
                    .collect()
            }
            Backend::Homebrew => {
                let output = read(self.command().args(["outdated", "--json=v2"]), &[])?;
                let data: Value = serde_json::from_str(&output)?;
                let mut updates = Vec::new();
                for (field, origin) in [("formulae", "Formula"), ("casks", "Cask")] {
                    for record in data[field].as_array().into_iter().flatten() {
                        let (Some(name), Some(version)) =
                            (record["name"].as_str(), record["current_version"].as_str())
                        else {
                            continue;
                        };
                        let installed = record["installed_versions"]
                            .as_array()
                            .and_then(|values| values.last())
                            .and_then(Value::as_str)
                            .or_else(|| record["installed_versions"].as_str())
                            .unwrap_or_default();
                        let mut offer = named(Backend::Homebrew, name, name, installed);
                        offer.key.origin = origin.to_owned();
                        updates.push(Update {
                            installed: offer,
                            available: version.to_owned(),
                        });
                    }
                }
                updates
            }
            Backend::WinGet => self
                .winget_installed(true)?
                .into_iter()
                .filter_map(|(installed, available)| {
                    Some(Update {
                        installed,
                        available: available?,
                    })
                })
                .collect(),
            Backend::Chocolatey => read(self.command().args(["outdated", "--limit-output"]), &[2])?
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split('|');
                    let (id, old, new) = (fields.next()?, fields.next()?, fields.next()?);
                    let pinned = fields.next()?.eq_ignore_ascii_case("true");
                    (!pinned).then(|| Update {
                        installed: named(Backend::Chocolatey, id, id, old),
                        available: new.to_owned(),
                    })
                })
                .collect(),
            _ => bail!("Unsupported software provider"),
        })
    }

    pub(super) fn desktop_command(&self, key: &Key, op: Operation) -> Result<Command> {
        use Operation::*;
        let mut cmd = self.command();
        match self.backend {
            Backend::Flatpak => {
                validate_id(&key.origin)?;
                anyhow::ensure!(
                    ["user", "system"].contains(&key.scope.as_str()),
                    "Unknown Flatpak installation"
                );
                cmd.arg(match op {
                    Install => "install",
                    Update => "update",
                    Remove => "uninstall",
                })
                .arg(format!("--{}", key.scope))
                .args(["--noninteractive", "-y", "--"]);
                if op == Install {
                    cmd.arg(&key.origin);
                }
                cmd.arg(&key.id);
            }
            Backend::Homebrew => {
                let kind = match key.origin.as_str() {
                    "Cask" => "--cask",
                    "Formula" => "--formula",
                    _ => bail!("Unknown Homebrew package type"),
                };
                cmd.args([
                    match op {
                        Install => "install",
                        Update => "upgrade",
                        Remove => "uninstall",
                    },
                    kind,
                    "--",
                    &key.id,
                ]);
            }
            Backend::WinGet => {
                cmd.args([
                    match op {
                        Install => "install",
                        Update => "upgrade",
                        Remove => "uninstall",
                    },
                    "--exact",
                    "--id",
                    &key.id,
                    "--disable-interactivity",
                ]);
                if op != Remove {
                    cmd.arg("--accept-package-agreements");
                }
                if !key.origin.is_empty() {
                    cmd.args(["--source", &key.origin]);
                }
            }
            Backend::Chocolatey => {
                let args = [
                    match op {
                        Install => "install",
                        Update => "upgrade",
                        Remove => "uninstall",
                    },
                    "--yes",
                    "--limit-output",
                    "--",
                    key.id.as_str(),
                ];
                #[cfg(windows)]
                {
                    cmd = crate::install::windows::elevated(&self.program, &args)?;
                }
                #[cfg(not(windows))]
                cmd.args(args);
            }
            _ => bail!("Unsupported software provider"),
        }
        Ok(cmd)
    }

    fn flatpak(&self, installed: bool, updates: bool) -> Result<Vec<Offer>> {
        let mut offers = Vec::new();
        let mut failure = None;
        let mut succeeded = false;
        for scope in ["user", "system"] {
            // flatpak list returns a partial ref. Query apps and runtimes
            // separately so their installed keys match remote-ls full refs.
            let kinds: &[&str] = if installed {
                &["app", "runtime"]
            } else {
                &[""]
            };
            for kind in kinds {
                let mut cmd = self.command();
                cmd.arg(if installed { "list" } else { "remote-ls" })
                    .arg(format!("--{scope}"))
                    .arg("--columns=ref:full,name:full,version:full,origin:full,description:full");
                if installed {
                    cmd.arg(format!("--{kind}"));
                }
                if updates {
                    cmd.arg("--updates");
                }
                match read(&mut cmd, &[]) {
                    Ok(output) => {
                        succeeded = true;
                        offers.extend(
                            output
                                .lines()
                                .filter_map(|line| flatpak_row(line, scope, kind)),
                        );
                    }
                    Err(error) => failure = Some(error),
                }
            }
        }
        if !succeeded && let Some(error) = failure {
            return Err(error);
        }
        Ok(offers)
    }

    fn winget(&self, args: &[&str]) -> Result<String> {
        read(
            self.command().args(args).args(["--disable-interactivity"]),
            &[
                0x8A15_0014_u32 as i32, // APPINSTALLER_CLI_ERROR_NO_APPLICATIONS_FOUND
            ],
        )
    }

    fn winget_installed(&self, updates: bool) -> Result<Vec<(Offer, Option<String>)>> {
        let args: &[&str] = if updates {
            &["list", "--upgrade-available"]
        } else {
            &["list"]
        };
        Ok(winget_rows(&self.winget(args)?)
            .into_iter()
            .filter_map(|fields| {
                let [name, id, version, ..] = fields.as_slice() else {
                    return None;
                };
                let mut offer = named(Backend::WinGet, id, name, version);
                offer.key.origin = fields.get(4).cloned().unwrap_or_default();
                let available = fields.get(3).filter(|field| !field.is_empty()).cloned();
                Some((offer, available))
            })
            .collect())
    }
}

fn flatpak_row(line: &str, scope: &str, kind: &str) -> Option<Offer> {
    let mut fields = line.splitn(5, '\t');
    let reference = fields.next()?;
    let full_ref = if reference.starts_with("app/") || reference.starts_with("runtime/") {
        reference.to_owned()
    } else if !kind.is_empty() {
        format!("{kind}/{reference}")
    } else {
        return None;
    };
    let [kind, component, _, _] = full_ref.split('/').collect::<Vec<_>>().try_into().ok()?;
    let mut offer = named(Backend::Flatpak, &full_ref, fields.next()?, fields.next()?);
    offer.kind = if kind == "app" {
        Kind::Desktop
    } else if component
        .split('.')
        .any(|part| part.eq_ignore_ascii_case("sdk"))
    {
        Kind::Sdk
    } else {
        Kind::Runtime
    };
    if kind == "app" {
        offer.component = Some(component.to_owned());
    }
    offer.key.origin = fields.next()?.to_owned();
    offer.key.scope = scope.to_owned();
    offer.summary = fields.next().unwrap_or_default().to_owned();
    Some(offer)
}

fn named(backend: Backend, id: &str, name: &str, version: &str) -> Offer {
    Offer::new(
        Key::new(backend, id),
        if name.is_empty() { id } else { name },
        version,
    )
}

fn chocolatey_rows(output: &str) -> Vec<Offer> {
    output
        .lines()
        .filter_map(|line| {
            let (id, version) = line.split_once('|')?;
            Some(named(Backend::Chocolatey, id, id, version))
        })
        .collect()
}

fn winget_rows(output: &str) -> Vec<Vec<String>> {
    let mut last_line = "";
    let mut lines = output.lines();
    for line in lines.by_ref() {
        let line = line.rsplit('\r').next().unwrap_or_default();
        if line.len() > 10 && line.bytes().all(|byte| byte == b'-') {
            break;
        }
        last_line = line;
    }
    let starts: Vec<_> = last_line
        .chars()
        .enumerate()
        .filter_map(|(index, ch)| {
            (ch != ' ' && (index == 0 || last_line.chars().nth(index - 1) == Some(' ')))
                .then_some(index)
        })
        .collect();
    if !(3..=5).contains(&starts.len()) {
        return Vec::new();
    }
    lines
        .filter_map(|line| {
            let chars: Vec<_> = line.chars().collect();
            let fields: Vec<String> = starts
                .iter()
                .enumerate()
                .map(|(index, &start)| {
                    let stop = starts.get(index + 1).copied().unwrap_or(chars.len());
                    chars
                        .get(start..stop.min(chars.len()))
                        .unwrap_or_default()
                        .iter()
                        .collect::<String>()
                        .trim()
                        .to_owned()
                })
                .collect();
            (validate_id(&fields[1]).is_ok() && !fields[2].is_empty()).then_some(fields)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatpak_installed_ref_matches_its_remote_update() {
        let old = flatpak_row(
            "org.videolan.VLC/x86_64/stable\tVLC\t3.0.20\tflathub\tMedia player",
            "user",
            "app",
        )
        .unwrap();
        let new = flatpak_row(
            "app/org.videolan.VLC/x86_64/stable\tVLC\t3.0.21\tflathub\tMedia player",
            "user",
            "",
        )
        .unwrap();
        assert_eq!(old.key, new.key);
        assert_eq!(new.component.as_deref(), Some("org.videolan.VLC"));
        assert_ne!(old.version, new.version);
    }

    #[test]
    fn flatpak_install_targets_the_selected_remote_and_scope() {
        let provider = SystemProvider {
            backend: Backend::Flatpak,
            program: "flatpak".into(),
        };
        let offer = flatpak_row(
            "app/org.videolan.VLC/x86_64/stable\tVLC\t3.0.23\tflathub\tMedia player",
            "user",
            "",
        )
        .unwrap();
        let command = provider
            .desktop_command(&offer.key, Operation::Install)
            .unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "install",
                "--user",
                "--noninteractive",
                "-y",
                "--",
                "flathub",
                "app/org.videolan.VLC/x86_64/stable"
            ],
        );
    }

    #[test]
    fn parses_winget_rows_with_an_empty_available_column() {
        let output = "Name       Id            Version Available Source\n-------------------------------------------------\nVLC media  VideoLAN.VLC  3.0.21            winget\n";
        let rows = winget_rows(output);
        assert_eq!(
            rows[0],
            ["VLC media", "VideoLAN.VLC", "3.0.21", "", "winget"]
        );
    }
}
