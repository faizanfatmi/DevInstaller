use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::{
    catalog::Format,
    providers::{self, Log, command, run},
};

pub fn is_portable(format: Format) -> bool {
    matches!(
        format,
        Format::Binary | Format::AppImage | Format::App | Format::Dmg
    )
}

pub fn filename(name: &str) -> Result<&str> {
    use std::path::Component;
    let mut parts = Path::new(name).components();
    anyhow::ensure!(
        matches!(parts.next(), Some(Component::Normal(part)) if part == name)
            && parts.next().is_none()
            && !name.contains([':', '\\'])
            && !name.ends_with(['.', ' ']),
        "Invalid installed filename"
    );
    Ok(name)
}

pub fn hash_file(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

pub fn download(
    url: &str,
    sha256: &str,
    format: Format,
    dir: &Path,
    log: &Log<'_>,
) -> Result<PathBuf> {
    download_payload(url, Some(sha256), format, dir, log)
}

pub fn download_appimage(
    url: &str,
    sha256: Option<&str>,
    dir: &Path,
    log: &Log<'_>,
) -> Result<PathBuf> {
    let path = download_payload(url, sha256, Format::AppImage, dir, log)?;
    let mut header = [0; 20];
    File::open(&path)?.read_exact(&mut header)?;
    let expected_machine = match std::env::consts::ARCH {
        "x86_64" => 62,
        "x86" => 3,
        "aarch64" => 183,
        "arm" => 40,
        "riscv64" => 243,
        _ => bail!("AppImage validation is unavailable for this architecture"),
    };
    anyhow::ensure!(
        &header[..4] == b"\x7fELF"
            && &header[8..10] == b"AI"
            && matches!(header[10], 1 | 2)
            && header[5] == 1
            && u16::from_le_bytes([header[18], header[19]]) == expected_machine,
        "The download is not an AppImage for this architecture"
    );
    Ok(path)
}

fn download_payload(
    url: &str,
    sha256: Option<&str>,
    format: Format,
    dir: &Path,
    log: &Log<'_>,
) -> Result<PathBuf> {
    let uri: ureq::http::Uri = url.parse()?;
    anyhow::ensure!(
        uri.scheme_str() == Some("https") && uri.host().is_some(),
        "Installer URL must use HTTPS"
    );
    anyhow::ensure!(
        sha256.is_none_or(
            |sha256| sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit())
        ),
        "Missing or invalid SHA-256 digest"
    );
    let client: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(900)))
        .build()
        .into();
    let mut response = client
        .get(uri)
        .header("User-Agent", "DevInstaller")
        .call()?;
    let filename = match format {
        Format::Binary => "download",
        Format::AppImage => "download.AppImage",
        Format::Sh => "install.sh",
        Format::Bat => "install.bat",
        Format::Ps1 => "install.ps1",
        Format::Exe => "install.exe",
        Format::Msi => "install.msi",
        Format::Dmg => "install.dmg",
        Format::Pkg => "install.pkg",
        Format::App => bail!("Provide a macOS app bundle in a disk image"),
    };
    let path = dir.join(filename);
    let mut file = File::options().write(true).create_new(true).open(&path)?;
    let mut reader = response.body_mut().as_reader();
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut downloaded = 0u64;
    let mut reported = 0;
    log(format!("Downloading {url}"));
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let chunk = &buffer[..count];
        downloaded += count as u64;
        anyhow::ensure!(
            downloaded <= 8 * 1024 * 1024 * 1024,
            "Installer exceeds the 8 GiB download limit"
        );
        file.write_all(chunk)?;
        digest.update(chunk);
        let mib = downloaded / (1024 * 1024);
        if mib >= reported + 8 {
            log(format!("Downloaded {mib} MiB"));
            reported = mib;
        }
    }
    let actual = format!("{:x}", digest.finalize());
    if let Some(sha256) = sha256 {
        verify_digest(&actual, sha256)?;
        log(format!("Verified download ({downloaded} bytes)"));
    } else {
        log(format!("Downloaded {downloaded} bytes · SHA-256 {actual}"));
    }
    file.sync_all()?;
    Ok(path)
}

fn verify_digest(actual: &str, expected: &str) -> Result<()> {
    anyhow::ensure!(
        actual.eq_ignore_ascii_case(expected),
        "Installer SHA-256 mismatch"
    );
    Ok(())
}

pub fn install_payload(source: &Path, target: &Path, format: Format, log: &Log<'_>) -> Result<()> {
    let parent = target.parent().context("Invalid install directory")?;
    fs::create_dir_all(parent)?;
    if format == Format::App {
        anyhow::ensure!(cfg!(target_os = "macos"), "App bundles require macOS");
        anyhow::ensure!(
            source.join("Contents/Info.plist").is_file(),
            "Invalid macOS app bundle"
        );
        let stage = tempfile::tempdir_in(parent)?;
        let bundle = stage.path().join("app");
        run(
            command("/usr/bin/ditto").args([source, bundle.as_path()]),
            log,
        )?;
        anyhow::ensure!(!target.exists(), "{} already exists", target.display());
        fs::rename(bundle, target)?;
    } else {
        let mut stage = tempfile::NamedTempFile::new_in(parent)?;
        io::copy(&mut File::open(source)?, stage.as_file_mut())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            stage
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        stage.as_file().sync_all()?;
        stage
            .persist(target)
            .with_context(|| format!("Could not replace {}", target.display()))?;
    }
    log(format!("Installed {}", target.display()));
    Ok(())
}

pub fn install_dmg(source: &Path, log: &Log<'_>) -> Result<PathBuf> {
    anyhow::ensure!(cfg!(target_os = "macos"), "Disk images require macOS");
    let mount = tempfile::tempdir()?;
    run(
        command("/usr/bin/hdiutil")
            .args(["attach", "-readonly", "-nobrowse", "-mountpoint"])
            .arg(mount.path())
            .arg(source),
        log,
    )?;
    let installed = (|| {
        let apps: Vec<_> = fs::read_dir(mount.path())?
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && entry.path().extension().is_some_and(|ext| ext == "app")
            })
            .collect();
        let [app] = apps.as_slice() else {
            bail!("Disk image must contain one app bundle. Open other disk images with Finder.");
        };
        let home = directories::UserDirs::new().context("No home directory")?;
        let target = home.home_dir().join("Applications").join(app.file_name());
        install_payload(&app.path(), &target, Format::App, log)?;
        Ok(target)
    })();
    if let Err(error) = run(
        command("/usr/bin/hdiutil").arg("detach").arg(mount.path()),
        log,
    ) {
        log(format!("Could not detach disk image: {error:#}"));
        let _ = mount.keep();
    }
    installed
}

pub fn run_installer(path: &Path, format: Format, elevate: bool, log: &Log<'_>) -> Result<()> {
    if let Some(parent) = path.parent() {
        log(format!("Installer folder · {}", parent.display()));
    }
    let mut cmd = installer(path, format, elevate)?;
    if let Some(parent) = path.parent() {
        cmd.current_dir(parent);
    }
    let status = providers::stream(&mut cmd, log)?;
    if status.success() {
        return Ok(());
    }
    if cfg!(windows) && matches!(status.code(), Some(1641 | 3010)) {
        log("Installer completed. Restart Windows to finish.".to_owned());
        return Ok(());
    }
    bail!("Installer exited with {status}")
}

pub fn shell_for(path: &Path) -> &'static str {
    let mut prefix = [0u8; 256];
    let count = File::open(path)
        .and_then(|mut file| file.read(&mut prefix))
        .unwrap_or(0);
    let shebang = prefix[..count]
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    if let Some(command) = std::str::from_utf8(shebang)
        .ok()
        .and_then(|line| line.strip_prefix("#!"))
    {
        let mut args = command.split_whitespace();
        let shell = match args.next() {
            Some("/usr/bin/env") => args.find(|arg| *arg != "-S"),
            direct => direct.and_then(|part| part.rsplit('/').next()),
        };
        if shell == Some("bash") && Path::new("/bin/bash").is_file() {
            return "/bin/bash";
        }
        if shell == Some("zsh") && Path::new("/bin/zsh").is_file() {
            return "/bin/zsh";
        }
    }
    "/bin/sh"
}

fn installer(path: &Path, format: Format, elevate: bool) -> Result<Command> {
    match format {
        Format::Sh if cfg!(target_os = "linux") => {
            let mut cmd = if elevate {
                let mut auth = command("/usr/bin/pkexec");
                auth.arg(shell_for(path));
                auth
            } else {
                command(shell_for(path))
            };
            cmd.arg(path);
            Ok(cmd)
        }
        Format::Sh if cfg!(target_os = "macos") && !elevate => {
            let mut cmd = command(shell_for(path));
            cmd.arg(path);
            Ok(cmd)
        }
        Format::Sh | Format::Pkg if cfg!(target_os = "macos") => {
            let prefix = if format == Format::Pkg {
                "/usr/sbin/installer -target / -pkg ".to_owned()
            } else {
                format!("{} ", shell_for(path))
            };
            let mut cmd = command("/usr/bin/osascript");
            cmd.args(["-e", "on run argv", "-e",
                &format!("do shell script (\"{prefix}\" & quoted form of item 1 of argv) with administrator privileges"),
                "-e", "end run"]).arg(path);
            Ok(cmd)
        }
        #[cfg(windows)]
        Format::Bat | Format::Ps1 | Format::Exe | Format::Msi => {
            super::windows::installer(path, format, elevate)
        }
        _ => bail!("Unsupported installer format on this platform"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_payload_with_a_different_digest() {
        assert!(verify_digest(&"a".repeat(64), &"b".repeat(64)).is_err());
        assert!(verify_digest(&"a".repeat(64), &"A".repeat(64)).is_ok());
    }
}
