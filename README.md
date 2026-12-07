# DevInstaller

<img src="logo.png" width="64" height="64" alt="DevInstaller logo">

DevInstaller brings desktop apps, command-line tools, libraries, SDKs, runtimes, and drivers into one searchable desktop store. Choose an install source from the product’s dropdown when it has several compatible sources. The Installed and Updates pages manage each installation through its original source.

| Platform | Configured software sources | Local installers |
| --- | --- | --- |
| Linux | APT, DNF, pacman, Zypper, PackageKit, Flatpak, AppStream, [AppImageHub](https://appimage.github.io/), and bundled direct-download recipes | AppImages, portable binaries, and shell scripts |
| Windows | WinGet, Chocolatey, and bundled downloads | Portable executables, EXE, MSI, BAT, CMD, and PowerShell scripts |
| macOS | Homebrew formulae and casks, plus bundled downloads | Portable binaries, APP bundles, DMG files containing an app bundle, PKG, and shell scripts |

The app detects tools available on the current machine. Linux systems with an unsupported native package manager can still use compatible portable sources and configured Flatpak remotes. Native system packages use normal package-manager privileges and restrictions. On Arch, pacman applies updates as a full system upgrade.

DevInstaller groups sources by AppStream identity and known package aliases. AppImageHub listings link to publisher or community downloads. DevInstaller checks the AppImage format and architecture and verifies SHA-256 when the source publishes a digest. Curated downloads always require a digest. Selecting a public Flathub source can install the Flatpak prerequisite and add the user Flathub remote if needed.

The included jq and Neovim recipes and versioned AppImageHub releases can report updates in Updates. Portable files installed through DevInstaller can be removed from Installed. One-off scripts and graphical installers may only provide an execution record. Install from file previews the interpreter and privilege level before running an installer.

DevInstaller adds the directory for its managed Windows command-line executables to the user PATH when needed. Open a new terminal after a change. WinGet, Chocolatey, and external installers manage their own PATH changes. On Linux and macOS, managed commands are placed in the user’s executable directory, usually `~/.local/bin`.

## Build

The `rust-toolchain.toml` file pins Rust. Linux builds also need Clang, fontconfig, Wayland, X11, xkbcommon, and Vulkan development packages. Use the MSVC toolchain on Windows and Xcode on macOS.

```sh
cargo run --locked
cargo test --locked --lib --no-default-features
```

GitHub Actions runs native builds and publishes AppImage, Windows ZIP, and macOS DMG workflow artifacts. The current macOS bundle is ad-hoc signed. Rust code in this repository forbids unsafe code. GPUI and other dependencies handle platform APIs behind their own interfaces.

Licensed under [GPLv3](LICENSE).
