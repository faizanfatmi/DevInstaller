use std::{
    env, fs, io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result};
use winreg::{
    RegKey, RegValue,
    enums::{HKEY_CURRENT_USER, REG_EXPAND_SZ, REG_SZ},
};

use crate::{
    catalog::Format,
    providers::{command, read},
};

fn system(name: &str) -> PathBuf {
    PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
        .join("System32")
        .join(name)
}

fn powershell() -> Command {
    let mut cmd = command(system("WindowsPowerShell/v1.0/powershell.exe"));
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive"]);
    cmd
}

pub fn elevated(program: &Path, args: &[&str]) -> Result<Command> {
    let program = program.to_str().context("Invalid installer path")?;
    let args = args
        .iter()
        .map(|word| windows_quote(word))
        .collect::<Vec<_>>()
        .join(" ");
    let mut cmd = powershell();
    cmd.args(["-Command", &format!(
        "$ErrorActionPreference = 'Stop'; $p = Start-Process -FilePath {} -ArgumentList {} -Verb RunAs -PassThru -Wait; exit $p.ExitCode",
        ps_literal(program), ps_literal(&args)
    )]);
    Ok(cmd)
}

fn ps_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn windows_quote(text: &str) -> String {
    let mut output = String::from("\"");
    let mut slashes = 0;
    for ch in text.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        output.push_str(&"\\".repeat(if ch == '"' { slashes * 2 + 1 } else { slashes }));
        slashes = 0;
        output.push(ch);
    }
    output.push_str(&"\\".repeat(slashes * 2));
    output.push('"');
    output
}

pub(super) fn installer(path: &Path, format: Format, elevate: bool) -> Result<Command> {
    let text = path.to_str().context("Invalid installer path")?;
    match format {
        Format::Exe if !elevate => Ok(command(path)),
        Format::Exe => {
            let mut cmd = powershell();
            cmd.args(["-Command", &format!(
                "$ErrorActionPreference = 'Stop'; $p = Start-Process -FilePath {} -Verb RunAs -PassThru -Wait; exit $p.ExitCode",
                ps_literal(text)
            )]);
            Ok(cmd)
        }
        Format::Msi => {
            let root = system("msiexec.exe");
            let args = ["/i", text, "/norestart"];
            if elevate {
                elevated(&root, &args)
            } else {
                let mut cmd = command(root);
                cmd.args(args);
                Ok(cmd)
            }
        }
        Format::Ps1 => {
            let root = system("WindowsPowerShell/v1.0/powershell.exe");
            let args = ["-NoProfile", "-NonInteractive", "-File", text];
            if elevate {
                elevated(&root, &args)
            } else {
                let mut cmd = command(root);
                cmd.args(args);
                Ok(cmd)
            }
        }
        Format::Bat => {
            // cmd.exe expands percent references inside quoted paths.
            anyhow::ensure!(
                !text.contains(['%', '!', '"']),
                "Move the batch file to a path without percent signs or exclamation marks"
            );
            let root = system("cmd.exe");
            let raw = format!("/d /v:off /s /c \"\"{text}\"\"");
            if elevate {
                let mut cmd = powershell();
                cmd.args(["-Command", &format!(
                    "$ErrorActionPreference = 'Stop'; $p = Start-Process -FilePath {} -ArgumentList {} -Verb RunAs -PassThru -Wait; exit $p.ExitCode",
                    ps_literal(root.to_str().context("Invalid system path")?), ps_literal(&raw)
                )]);
                Ok(cmd)
            } else {
                let mut cmd = command(root);
                cmd.raw_arg(raw);
                Ok(cmd)
            }
        }
        _ => anyhow::bail!("Unsupported Windows installer type"),
    }
}

pub fn refresh_environment() {
    // .NET broadcasts WM_SETTINGCHANGE for user environment writes. Deleting
    // this reserved, absent value lets us retain PATH's original registry type.
    let _ = read(powershell().args(["-Command",
        "[Environment]::SetEnvironmentVariable('DEVINSTALLER_ENVIRONMENT_REFRESH', $null, 'User')"]), &[]);
}

fn expand_path_entry(entry: &str) -> String {
    let mut remaining = entry;
    let mut output = String::new();
    while let Some((before, rest)) = remaining.split_once('%') {
        let Some((name, after)) = rest.split_once('%') else {
            break;
        };
        output.push_str(before);
        if let Ok(value) = env::var(name) {
            output.push_str(&value);
        } else {
            output.push('%');
            output.push_str(name);
            output.push('%');
        }
        remaining = after;
    }
    output.push_str(remaining);
    output
}

fn equivalent(a: &str, b: &str) -> bool {
    let clean = |text: &str| {
        text.trim()
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_lowercase()
    };
    clean(a) == clean(b)
}

fn read_path(key: &RegKey) -> Result<(String, winreg::enums::RegType)> {
    let raw = match key.get_raw_value("Path") {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((String::new(), REG_EXPAND_SZ));
        }
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        matches!(raw.vtype, REG_EXPAND_SZ | REG_SZ),
        "Unsupported Windows PATH registry value"
    );
    let chars: Vec<_> = raw
        .bytes
        .chunks_exact(2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .collect();
    let path = std::ffi::OsString::from_wide(&chars)
        .into_string()
        .map_err(|_| anyhow::anyhow!("Your user PATH is not valid Unicode"))?;
    Ok((path.trim_end_matches('\0').to_owned(), raw.vtype))
}

fn save_path(key: &RegKey, path: &str, kind: winreg::enums::RegType) -> Result<()> {
    let bytes = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    key.set_raw_value("Path", &RegValue { bytes, vtype: kind })?;
    refresh_environment();
    Ok(())
}

pub fn add_path(dir: &Path, root: &Path) -> Result<bool> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey("Environment")?;
    let text = dir.to_str().context("Invalid PATH directory")?;
    anyhow::ensure!(
        !text.contains(';'),
        "Install directory contains a PATH separator"
    );
    let (path, kind) = read_path(&key)?;
    if path
        .split(';')
        .any(|entry| equivalent(&expand_path_entry(entry), text))
    {
        return Ok(false);
    }
    let separator = if path.is_empty() || path.ends_with(';') {
        ""
    } else {
        ";"
    };
    let marker = root.join("owned-path-entry");
    fs::write(&marker, text)?;
    if let Err(error) = save_path(&key, &format!("{path}{separator}{text}"), kind) {
        let _ = fs::remove_file(marker);
        return Err(error);
    }
    Ok(true)
}

pub fn remove_path(dir: &Path, root: &Path) -> Result<()> {
    let marker = root.join("owned-path-entry");
    let owned = match fs::read_to_string(&marker) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if dir.to_str() != Some(owned.as_str()) {
        return Ok(());
    }
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey("Environment")?;
    let (path, kind) = read_path(&key)?;
    let mut entries: Vec<_> = path.split(';').collect();
    if let Some(index) = entries.iter().rposition(|entry| *entry == owned) {
        entries.remove(index);
        save_path(&key, &entries.join(";"), kind)?;
    }
    fs::remove_file(marker)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_windows_arguments_and_preserves_path_comparison() {
        assert_eq!(
            windows_quote("C:\\Program Files\\"),
            "\"C:\\Program Files\\\\\""
        );
        assert!(equivalent("C:\\BIN", " \"c:/bin/\" "));
        assert_eq!(ps_literal("C:\\a'b"), "'C:\\a''b'");
    }
}
