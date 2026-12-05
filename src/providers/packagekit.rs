//! PackageKit transactions use structured package IDs and the system polkit agent.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use zbus::{
    blocking::{Connection, Proxy, connection::Builder},
    zvariant::OwnedObjectPath,
};

use super::{Log, Operation, Update};
use crate::catalog::{Backend, Key, Offer};

const SERVICE: &str = "org.freedesktop.PackageKit";
const OBJECT: &str = "/org/freedesktop/PackageKit";
const TRANSACTION: &str = "org.freedesktop.PackageKit.Transaction";
const FILTER_NONE: u64 = 1 << 1;
const FILTER_INSTALLED: u64 = 1 << 2;
const FILTER_AVAILABLE: u64 = 1 << 3;
const ONLY_TRUSTED: u64 = 1 << 2;
const SUCCESS: u32 = 1;

struct Package {
    raw: String,
    offer: Offer,
}

impl Package {
    fn from_signal(raw: String, summary: String) -> Option<Self> {
        let mut parts = raw.splitn(4, ';');
        let (name, version, arch, origin) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let mut key = Key::new(Backend::PackageKit, name);
        key.origin = origin
            .strip_prefix("installed:")
            .unwrap_or(origin)
            .to_owned();
        if key.origin == "installed" {
            key.origin.clear();
        }
        key.scope = arch.to_owned();
        let mut offer = Offer::new(key, name, version);
        offer.summary = summary;
        Some(Self { raw, offer })
    }
}

fn connect() -> Result<Connection> {
    Ok(Builder::system()?
        .method_timeout(Duration::from_secs(25))
        .build()?)
}

pub(super) fn available() -> bool {
    let roles = connect().and_then(|connection| {
        let proxy = Proxy::new(&connection, SERVICE, OBJECT, SERVICE)?;
        Ok(proxy.get_property::<u64>("Roles")?)
    });
    // GetPackages, GetUpdates, InstallPackages, RemovePackages, Resolve,
    // SearchNames and UpdatePackages from PkRoleEnum.
    roles.is_ok_and(|roles| {
        [5, 9, 11, 14, 17, 21, 22]
            .iter()
            .all(|bit| roles & (1 << bit) != 0)
    })
}

fn transaction(
    submit: impl FnOnce(&Proxy<'_>) -> zbus::Result<()>,
    log: Option<&Log<'_>>,
) -> Result<Vec<Package>> {
    let connection = connect()?;
    let service = Proxy::new(&connection, SERVICE, OBJECT, SERVICE)?;
    let path: OwnedObjectPath = service.call("CreateTransaction", &())?;
    let proxy = Proxy::new(&connection, SERVICE, path, TRANSACTION)?;
    let signals = proxy.receive_all_signals()?;
    // These hints are advisory. The transaction still works when an older
    // server has no corresponding hint support.
    let hints = [if log.is_some() {
        "interactive=true"
    } else {
        "interactive=false"
    }];
    let _ = proxy.call::<_, _, ()>("SetHints", &(&hints[..],));
    submit(&proxy)?;
    let mut packages = Vec::new();
    let mut problem = None;
    for message in signals {
        let header = message.header();
        let Some(name) = header.member() else {
            continue;
        };
        match name.as_str() {
            "Package" => {
                let (_, id, summary) = message.body().deserialize::<(u32, String, String)>()?;
                if let Some(package) = Package::from_signal(id, summary) {
                    if let Some(log) = log {
                        log(format!("{} {}", package.offer.name, package.offer.version));
                    }
                    packages.push(package);
                }
            }
            "ErrorCode" => {
                let (code, detail) = message.body().deserialize::<(u32, String)>()?;
                problem = Some(format!("{detail} (PackageKit error {code})"));
            }
            "RequireRestart" => {
                if let Some(log) = log {
                    log("A restart may be required to finish the transaction.".into());
                }
            }
            "Finished" => {
                let (exit, _) = message.body().deserialize::<(u32, u32)>()?;
                if exit == SUCCESS {
                    return Ok(packages);
                }
                bail!(
                    "{}",
                    problem.unwrap_or_else(|| format!(
                        "PackageKit transaction ended with status {exit}"
                    ))
                );
            }
            "Destroy" => break,
            _ => {}
        }
    }
    bail!("PackageKit closed the transaction before reporting a result")
}

pub(super) fn search(query: &str) -> Result<Vec<Offer>> {
    let packages = if query.is_empty() {
        transaction(|proxy| proxy.call("GetPackages", &(FILTER_NONE,)), None)?
    } else {
        transaction(
            |proxy| proxy.call("SearchNames", &(FILTER_NONE, &[query][..])),
            None,
        )?
    };
    Ok(packages.into_iter().map(|package| package.offer).collect())
}

fn installed_packages() -> Result<Vec<Package>> {
    transaction(
        |proxy| proxy.call("GetPackages", &(FILTER_INSTALLED,)),
        None,
    )
}

pub(super) fn installed() -> Result<Vec<Offer>> {
    Ok(installed_packages()?
        .into_iter()
        .map(|package| package.offer)
        .collect())
}

fn candidates() -> Result<Vec<Package>> {
    transaction(|proxy| proxy.call("GetUpdates", &(FILTER_NONE,)), None)
}

pub(super) fn updates() -> Result<Vec<Update>> {
    let installed = installed()?;
    Ok(candidates()?
        .into_iter()
        .filter_map(|package| {
            let offer = package.offer;
            let installed = installed
                .iter()
                .find(|item| item.key.id == offer.key.id && item.key.scope == offer.key.scope)?;
            Some(Update {
                installed: installed.clone(),
                available: offer.version,
            })
        })
        .collect())
}

pub(super) fn apply(key: &Key, operation: Operation, log: &Log<'_>) -> Result<()> {
    let packages = match operation {
        Operation::Install => transaction(
            |proxy| proxy.call("Resolve", &(FILTER_AVAILABLE, &[key.id.as_str()][..])),
            None,
        )?,
        Operation::Update => candidates()?,
        Operation::Remove => installed_packages()?,
    };
    let package = packages.iter().find(|package| {
        package.offer.key.id == key.id && package.offer.key.scope == key.scope
            && (operation == Operation::Update || package.offer.key.origin == key.origin)
    }).context("The selected package is no longer available from this source. Refresh the store and try again.")?;
    let ids = &[package.raw.as_str()][..];
    transaction(
        |proxy| match operation {
            Operation::Install => proxy.call("InstallPackages", &(ONLY_TRUSTED, ids)),
            Operation::Update => proxy.call("UpdatePackages", &(ONLY_TRUSTED, ids)),
            Operation::Remove => proxy.call("RemovePackages", &(ONLY_TRUSTED, ids, false, false)),
        },
        Some(log),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_hyphenated_names_and_repository_identity() {
        let package = Package::from_signal(
            "graphics-driver;10.3-2;x86_64;installed:updates".into(),
            String::new(),
        )
        .unwrap();
        assert_eq!(package.offer.key.id, "graphics-driver");
        assert_eq!(package.offer.key.origin, "updates");
        assert_eq!(package.offer.key.scope, "x86_64");
        assert_eq!(package.offer.version, "10.3-2");
        assert_eq!(
            package.raw,
            "graphics-driver;10.3-2;x86_64;installed:updates"
        );
    }
}
