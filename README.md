# DevInstaller

<img src="logo.png" width="64" height="64" alt="DevInstaller logo">

DevInstaller brings desktop apps, command-line tools, libraries, SDKs, runtimes, and drivers into one searchable desktop store. Choose an install source from the product’s dropdown when it has several compatible sources. The Installed and Updates pages manage each installation through its original source.

| Platform | Configured software sources | Local installers |
| --- | --- | --- |
| Linux | APT, DNF, pacman, Zypper, PackageKit, Flatpak, AppStream, [AppImageHub](https://appimage.github.io/), and publisher releases | AppImages, portable binaries, and shell scripts |
| Windows | WinGet, Chocolatey, and publisher releases | Portable executables, EXE, MSI, BAT, CMD, and PowerShell scripts |
| macOS | Homebrew formulae and casks, plus publisher releases | Portable binaries, APP bundles, DMG files containing an app bundle, PKG, and shell scripts |

The app detects tools available on the current machine. Linux systems with an unsupported native package manager can still use compatible portable sources and configured Flatpak remotes. Native system packages use normal package-manager privileges and restrictions. On Arch, pacman applies updates as a full system upgrade.

DevInstaller loads listings at runtime from configured providers and groups sources by AppStream identity and known package aliases. The storefront uses system icons and displays artwork from AppImageHub and Flathub metadata where available. AppImageHub listings link to publisher or community downloads. DevInstaller checks the AppImage format and architecture and verifies SHA-256 when the source publishes a digest. Direct publisher releases always require a SHA-256 digest. Selecting a public Flathub source can install the Flatpak prerequisite and add the user Flathub remote if needed.

DevInstaller checks GitHub Releases for compatible jq and Neovim downloads. These and versioned AppImageHub downloads can report updates in Updates. Portable files installed through DevInstaller can be removed from Installed. One-off scripts and graphical installers may only provide an execution record. Install from file previews the interpreter and privilege level before running an installer.

DevInstaller adds the directory for its managed Windows command-line executables to the user PATH when needed. Open a new terminal after a change. WinGet, Chocolatey, and external installers manage their own PATH changes. On Linux and macOS, managed commands are placed in the user’s executable directory, usually `~/.local/bin`.

## Build

The `rust-toolchain.toml` file pins Rust. Linux builds also need Clang, fontconfig, Wayland, X11, xkbcommon, and Vulkan development packages. Use the MSVC toolchain on Windows and Xcode on macOS.

```sh
cargo run --locked
cargo test --locked --lib --no-default-features
```

Rust code in this repository forbids unsafe code. GPUI and other dependencies handle platform APIs behind their own interfaces.

## Continuous integration

Pushes run the Rust tests for each newly pushed Rust commit and a RustSec audit for each distinct dependency lockfile. Pull requests run tests, RustSec, and a desktop build for each OS. CodeQL scans Rust on pushes and pull requests. Dependabot checks Cargo dependencies and GitHub Actions weekly.

Builds on `main` test and upload installable workflow artifacts for the full desktop matrix.

| Platform | Architectures | Package |
| --- | --- | --- |
| Linux | x86-64, x86 (32-bit), ARM64, ARMv7 (32-bit) | AppImage |
| Windows | x86-64, x86 (32-bit), ARM64 | ZIP |
| macOS | Intel x86-64, Apple Silicon ARM64 | DMG |

The macOS bundle is ad-hoc signed. Modern macOS supports 64-bit apps, and the supported Windows desktop ARM target is ARM64.

## Releases

To publish a version, put `release:1.3.0` on its own line in a commit message that reaches `main`. The workflow also accepts `relase:` and prerelease versions such as `1.3.0-rc.1`. Each marked commit is tested and packaged at its own revision with the requested version. GitHub publishes the `v1.3.0` tag and release once the full matrix succeeds. The release includes a `SHA256SUMS` file. Use a new version for each release.

Licensed under [GPLv3](LICENSE).
