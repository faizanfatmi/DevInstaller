use crate::catalog::{Backend, Kind, Offer};

pub(crate) fn classify(offer: &mut Offer, sections: &str) {
    if offer.kind != Kind::Package {
        return;
    }

    let id = offer.key.native_name().to_ascii_lowercase();
    let name = offer.name.to_ascii_lowercase();
    let summary = offer.summary.to_ascii_lowercase();
    let section = |values: &[&str]| {
        sections
            .split_whitespace()
            .any(|section| values.contains(&section.rsplit('/').next().unwrap_or(section)))
    };
    let identifier = |word: &str| {
        id.split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|part| part == word)
            || name
                .split(|ch: char| !ch.is_ascii_alphanumeric())
                .any(|part| part == word)
    };
    let described = |phrases: &[&str]| phrases.iter().any(|phrase| summary.contains(phrase));
    let suffix = |suffixes: &[&str]| suffixes.iter().any(|suffix| id.ends_with(suffix));

    offer.kind = if section(&["doc", "debug", "localization"])
        || suffix(&[
            "-doc", "-docs", "-dbg", "-dbgsym", "-data", "-debug", "-locale", "-lang",
        ])
        || described(&[
            "documentation for",
            "language pack for",
            "translation files for",
        ]) {
        Kind::Package
    } else if section(&["sdk", "devel-tools"])
        || identifier("sdk")
        || identifier("toolchain")
        || suffix(&["-headers"])
        || described(&[
            "software development kit",
            "development toolchain",
            "cross compiler",
        ])
    {
        Kind::Sdk
    } else if section(&["drivers", "firmware", "xorg-drivers"])
        || suffix(&["-dkms", "-firmware"])
        || described(&[
            "device driver",
            "graphics driver",
            "hardware driver",
            "kernel module",
            "firmware for",
            "display driver",
        ])
    {
        Kind::Driver
    } else if section(&["libs", "libdevel", "oldlibs", "libraries"])
        || suffix(&["-dev", "-devel", "-libs", "-bindings", "-static"])
        || summary.ends_with(" library")
        || described(&[
            "shared librar",
            "development librar",
            "library for",
            "bindings for",
            "library to",
            "library providing",
        ])
        || (id.starts_with("lib")
            && !id.starts_with("libre")
            && (summary.is_empty() || summary.contains("library")))
    {
        Kind::Library
    } else if identifier("runtime")
        || described(&["runtime environment", "runtime for", "language runtime"])
    {
        Kind::Runtime
    } else if section(&[
        "games",
        "graphics",
        "kde-applications",
        "gnome",
        "video",
        "sound",
        "editors",
    ]) || described(&[
        "graphical",
        "desktop application",
        "web browser",
        "image editor",
        "file manager",
        "multimedia player",
        "media player",
        "video player",
        "gui for",
    ]) {
        Kind::Desktop
    } else if section(&["shells"])
        || identifier("cli")
        || described(&[
            "command-line",
            "command line",
            "terminal-based",
            "text editor",
            "utility",
            "tool for",
            "package manager",
            "interpreter",
            "compiler",
            "version control system",
            "command shell",
        ])
    {
        Kind::CommandLine
    } else if offer.key.backend == Backend::WinGet {
        Kind::Desktop
    } else {
        Kind::Package
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Key;

    #[test]
    fn uses_sections_names_and_descriptions_for_unfamiliar_packages() {
        for (id, summary, section, expected) in [
            ("canary", "A graphical editor", "", Kind::Desktop),
            ("canary-cli", "", "", Kind::CommandLine),
            ("canary", "", "universe/libs", Kind::Library),
            ("canary-sdk", "", "", Kind::Sdk),
            (
                "canary",
                "Kernel module for wireless adapters",
                "",
                Kind::Driver,
            ),
            ("canary", "Runtime environment", "", Kind::Runtime),
            (
                "canary-sdk-docs",
                "Documentation for a development kit",
                "",
                Kind::Package,
            ),
            ("canary", "", "", Kind::Package),
        ] {
            let mut offer = Offer::new(Key::new(Backend::Pacman, id), id, "1.0");
            offer.summary = summary.into();
            classify(&mut offer, section);
            assert_eq!(offer.kind, expected, "{id}: {summary}");
        }
    }
}
