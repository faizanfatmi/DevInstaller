#!/usr/bin/env bash
set -euo pipefail

mode=${1:-native}
apt=(apt-get)
if [[ $EUID != 0 ]]; then
  apt=(sudo apt-get)
fi

libraries=(libfontconfig1-dev libssl-dev libwayland-dev libx11-xcb-dev
  libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev)
build_tools=(clang patch)
if [[ "$mode" == cross-armv7 ]]; then
  dpkg --add-architecture armhf
  export DEBIAN_FRONTEND=noninteractive
  for index in "${!libraries[@]}"; do
    libraries[$index]+=:armhf
  done
  build_tools+=(g++-arm-linux-gnueabihf pkg-config qemu-user)
  export CC_armv7_unknown_linux_gnueabihf=arm-linux-gnueabihf-gcc
  export CXX_armv7_unknown_linux_gnueabihf=arm-linux-gnueabihf-g++
  export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=arm-linux-gnueabihf-gcc
  export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_RUNNER='qemu-arm -L /'
  export PKG_CONFIG_ALLOW_CROSS_armv7_unknown_linux_gnueabihf=1
  export PKG_CONFIG_LIBDIR_armv7_unknown_linux_gnueabihf=/usr/lib/arm-linux-gnueabihf/pkgconfig:/usr/share/pkgconfig
elif [[ "$mode" == package-only ]]; then
  build_tools=(squashfs-tools)
fi

"${apt[@]}" update
"${apt[@]}" install -y --no-install-recommends \
  ca-certificates curl file "${build_tools[@]}" "${libraries[@]}"

tool_dir=$(mktemp -d)
trap 'rm -rf "$tool_dir"' EXIT
if [[ "$mode" != package-only ]]; then
  rustup target add "$RUST_TARGET"
  if [[ "$PACKAGE" == true && "$RUST_TARGET" == x86_64-unknown-linux-gnu ]]; then
    cargo test --locked --release --target "$RUST_TARGET" --all-targets
  elif [[ "$PACKAGE" == true ]]; then
    cargo test --locked --release --target "$RUST_TARGET" --lib --no-default-features
  fi

  cargo_options=()
  case "$RUST_TARGET" in
    i686-unknown-linux-gnu|armv7-unknown-linux-gnueabihf)
      # GPUI 0.2.2 passes a u64 to the X11 portal, which expects a 32-bit c_ulong here.
      cargo fetch --locked --target "$RUST_TARGET"
      gpui_archive=$(find "${CARGO_HOME:-$HOME/.cargo}/registry/cache" -name gpui-0.2.2.crate -print -quit)
      if [[ -z "$gpui_archive" ]]; then
        echo "Cargo did not download the pinned GPUI archive" >&2
        exit 1
      fi
      tar -xf "$gpui_archive" -C "$tool_dir"
      patch --batch --forward -d "$tool_dir/gpui-0.2.2" -p1 < "$(dirname "$0")/gpui-x11-32.patch"
      cargo_options=(--config "paths = [\"$tool_dir/gpui-0.2.2\"]")
      ;;
  esac
  cargo "${cargo_options[@]}" build --locked --release --target "$RUST_TARGET"
fi
if [[ "$PACKAGE" != true || "$mode" == cross-armv7 ]]; then
  exit 0
fi

case "$LINUXDEPLOY_ARCH" in
  x86_64) checksum=c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d ;;
  aarch64) checksum=620095110d693282b8ebeb244a95b5e911cf8f65f76c88b4b47d16ae6346fcff ;;
  i386) checksum=a2a88d142aac42db779483ca07c10dbf318b27f514691107fc88a202faae17b5 ;;
  armhf) checksum=e359161979fa4bee50b92ce7102fb510299caebf34f711d983fba7a8f4bb1c2e ;;
  *) echo "Unknown linuxdeploy architecture: $LINUXDEPLOY_ARCH" >&2; exit 1 ;;
esac
curl --fail --show-error --location --retry 3 \
  "https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-$LINUXDEPLOY_ARCH.AppImage" \
  -o "$tool_dir/linuxdeploy.AppImage"
echo "$checksum  $tool_dir/linuxdeploy.AppImage" | sha256sum -c -
linuxdeploy="$tool_dir/linuxdeploy.AppImage"
if [[ "$LINUXDEPLOY_ARCH" == armhf ]]; then
  # The pinned ARM AppImage's runtime is rejected by binfmt under QEMU.
  # Run its unpacked tools from the checked SquashFS payload instead.
  unsquashfs -no-progress -offset 793988 -dest "$tool_dir/linuxdeploy" "$linuxdeploy"
  linuxdeploy="$tool_dir/linuxdeploy/AppRun"
  export ARCH=armhf
  export PATH="$tool_dir/linuxdeploy/usr/bin:$PATH"
else
  chmod +x "$linuxdeploy"
fi
install -m644 logo.png "$tool_dir/io.devinstaller.DevInstaller.png"

mkdir -p dist
cd dist
install -Dm644 ../packaging/io.devinstaller.DevInstaller.metainfo.xml \
  AppDir/usr/share/metainfo/io.devinstaller.DevInstaller.appdata.xml
artifact="DevInstaller${RELEASE_VERSION:+-v$RELEASE_VERSION}-$ARTIFACT_SLUG.AppImage"
APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=1 OUTPUT="$artifact" "$linuxdeploy" \
  --appdir AppDir \
  --executable "../target/$RUST_TARGET/release/devinstaller" \
  --desktop-file ../packaging/io.devinstaller.DevInstaller.desktop \
  --icon-file "$tool_dir/io.devinstaller.DevInstaller.png" \
  --output appimage
test -x "$artifact"
