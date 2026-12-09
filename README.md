<p align="center">
  <img src="logo.png" width="96" height="96" alt="DevInstaller logo">
</p>

<h1 align="center">DevInstaller</h1>

<p align="center"><strong>Find, install, and update software from one desktop app.</strong></p>
<p align="center">Browse apps, command-line tools, libraries, SDKs, runtimes, and drivers on Linux, Windows, and macOS.</p>

<p align="center">
  <a href="https://github.com/faizanfatmi/DevInstaller/releases/tag/v2.0.0-rc1"><img src="https://img.shields.io/badge/Pre--release-v2.0.0--rc1-2563eb?logo=github" alt="Download DevInstaller v2.0.0-rc1"></a>
  <a href="https://github.com/faizanfatmi/DevInstaller/actions/workflows/build.yml"><img src="https://github.com/faizanfatmi/DevInstaller/actions/workflows/build.yml/badge.svg?branch=main" alt="DevInstaller CI on main"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-GPL--3.0--only-188957" alt="GPL-3.0-only license"></a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#features">Features</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="#credits">Credits</a>
</p>

![DevInstaller’s Explore page showing featured software and a unified app catalog](docs/screenshots/explore.webp)

## Download

**[DevInstaller v2.0.0-rc1](https://github.com/faizanfatmi/DevInstaller/releases/tag/v2.0.0-rc1)** is the current pre-release of the Rust desktop app.

| Platform | Downloads | Run the app |
| --- | --- | --- |
| **Linux** | [x86-64](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-linux-x86_64.AppImage) · [x86 (32-bit)](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-linux-x86.AppImage) · [ARM64](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-linux-arm64.AppImage) · [ARMv7 (32-bit)](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-linux-armv7.AppImage) | Make the AppImage executable and open it. |
| **Windows** | [x86-64](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-windows-x86_64.zip) · [x86 (32-bit)](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-windows-x86.zip) · [ARM64](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-windows-arm64.zip) | Extract the ZIP and run `DevInstaller.exe`. |
| **macOS** | [Apple Silicon](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-macos-arm64.dmg) · [Intel](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/DevInstaller-v2.0.0-rc1-macos-x86_64.dmg) | Open the DMG and drag DevInstaller to **Applications**. The bundle is ad-hoc signed. |

[SHA-256 checksums](https://github.com/faizanfatmi/DevInstaller/releases/download/v2.0.0-rc1/SHA256SUMS) · [All releases](https://github.com/faizanfatmi/DevInstaller/releases) · [Builds from `main`](https://github.com/faizanfatmi/DevInstaller/actions/workflows/build.yml?query=branch%3Amain)

The older `v1.2.0` release uses the **UniversalDevManager** name.

## Features

- **Explore and search a live catalog.** DevInstaller loads listings from detected providers at runtime and displays icons and screenshots where artwork is available.
- **Choose an install source.** Matching listings appear together, with a source dropdown when an app can be installed several ways.
- **Manage your library.** See detected installations and check for updates. DevInstaller uses the original provider for supported update and uninstall operations.
- **Install from a file.** Open a local installer, portable executable, or supported script. DevInstaller previews the install method before running it.
- **Use installed command-line tools.** DevInstaller adds its managed Windows executable directory to your user PATH. On Linux and macOS, managed commands usually go in `~/.local/bin`.

### Software sources

| Platform | Sources |
| --- | --- |
| **Linux** | APT, DNF, pacman, Zypper, PackageKit, Flatpak, AppImageHub, and compatible publisher releases. AppStream supplies desktop catalog metadata. |
| **Windows** | WinGet, Chocolatey, and compatible publisher downloads. |
| **macOS** | Homebrew formulae and casks, and compatible publisher downloads. |

Available sources depend on your system and its configuration. On Arch, pacman applies updates as a full system upgrade.

## Build from source

DevInstaller is built with **Rust and GPUI**, and the project’s Rust code forbids `unsafe`. The toolchain is pinned in [`rust-toolchain.toml`](rust-toolchain.toml).

```sh
git clone https://github.com/faizanfatmi/DevInstaller.git
cd DevInstaller
cargo run --locked
cargo test --locked --all-targets
```

Linux builds need Clang and the development packages for fontconfig, Wayland, X11, xkbcommon, and Vulkan. Windows builds use MSVC, and macOS builds use Xcode.

<details>
<summary>CI and release workflow</summary>

Pushes run Rust tests and RustSec audits. Pull requests also build the desktop app for each OS. CodeQL analyzes Rust on pushes and pull requests, and Dependabot checks Cargo and GitHub Actions dependencies weekly.

GitHub Actions publishes a release when a commit reaches `main` with a line such as `release:2.0.0-rc2`. The workflow tests that revision and waits for all nine packages before publishing the release with `SHA256SUMS`.

</details>

## Credits

| Contributor | Role |
| --- | --- |
| [**Faizan-Fatmi**](https://github.com/faizanfatmi) | Main developer |
| **Md Arif** | Designer and contributor of the new architecture idea |

DevInstaller is licensed under [GPL-3.0-only](LICENSE).
