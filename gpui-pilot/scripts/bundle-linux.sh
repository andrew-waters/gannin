#!/bin/sh
# Builds the GPUI app on Linux and packages a self-contained .tar.gz bundle
# containing the binary, .desktop entry, hicolor icons, and an install.sh
# script for ~/.local (or a custom PREFIX).
#
#   scripts/bundle-linux.sh             build, then package
#   scripts/bundle-linux.sh --no-build  package the last release build
#
# Environment variables:
#   MARKETING_VERSION  release version (defaults to Cargo.toml version)
#   BUILD_NUMBER       numeric build number (defaults to 0)
#   ARCH               target arch label (defaults to uname -m: x86_64/aarch64)
#   OUT                output tarball path (defaults to target/release/Gannin-GPUI-<ver>-linux-<arch>.tar.gz)
set -eu
cd "$(dirname "$0")/.."

version="${MARKETING_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
build="${BUILD_NUMBER:-0}"
arch="${ARCH:-$(uname -m)}"
case "$arch" in
    amd64) arch="x86_64" ;;
    arm64) arch="aarch64" ;;
esac

if [ "${1:-}" != "--no-build" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
    GANNIN_VERSION="$version" GANNIN_BUILD="$build" cargo build --release
fi

bin="target/release/gannin-gpui-pilot"
if [ ! -x "$bin" ]; then
    echo "error: missing release binary at $bin" >&2
    exit 1
fi

out="${OUT:-target/release/Gannin-GPUI-${version}-linux-${arch}.tar.gz}"
icons="../Gannin/Assets.xcassets/AppIcon.appiconset"
stage_root=$(mktemp -d)
trap 'rm -rf "$stage_root"' EXIT

bundle_dir="gannin-gpui-${version}-linux-${arch}"
stage="$stage_root/$bundle_dir"

mkdir -p \
    "$stage/bin" \
    "$stage/share/applications" \
    "$stage/share/icons/hicolor/128x128/apps" \
    "$stage/share/icons/hicolor/256x256/apps" \
    "$stage/share/icons/hicolor/512x512/apps"

cp "$bin" "$stage/bin/gannin"
chmod 755 "$stage/bin/gannin"

cp "$icons/icon_128x128.png" "$stage/share/icons/hicolor/128x128/apps/gannin-gpui-pilot.png"
cp "$icons/icon_256x256.png" "$stage/share/icons/hicolor/256x256/apps/gannin-gpui-pilot.png"
cp "$icons/icon_512x512.png" "$stage/share/icons/hicolor/512x512/apps/gannin-gpui-pilot.png"

# StartupWMClass and filename match APP_ID ("gannin-gpui-pilot") in src/shell.rs
# so Wayland and X11 docks pair the window with its launcher icon.
cat > "$stage/share/applications/gannin-gpui-pilot.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Gannin
Comment=GitHub, CI, PR reviews and agent sessions in one window
Exec=gannin %U
Icon=gannin-gpui-pilot
Terminal=false
Categories=Development;
StartupNotify=true
StartupWMClass=gannin-gpui-pilot
DESKTOP

cat > "$stage/install.sh" <<'INSTALL'
#!/bin/sh
# Installs Gannin (GPUI) into PREFIX (default: ~/.local).
# Usage:
#   ./install.sh              install to ~/.local
#   PREFIX=/usr/local ./install.sh
#   ./install.sh --uninstall  remove installed files from PREFIX
set -eu

src=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
prefix="${PREFIX:-$HOME/.local}"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f \
        "$prefix/bin/gannin" \
        "$prefix/share/applications/gannin-gpui-pilot.desktop" \
        "$prefix/share/icons/hicolor/128x128/apps/gannin-gpui-pilot.png" \
        "$prefix/share/icons/hicolor/256x256/apps/gannin-gpui-pilot.png" \
        "$prefix/share/icons/hicolor/512x512/apps/gannin-gpui-pilot.png"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$prefix/share/applications" 2>/dev/null || true
    echo "Uninstalled Gannin from $prefix"
    exit 0
fi

mkdir -p \
    "$prefix/bin" \
    "$prefix/share/applications" \
    "$prefix/share/icons/hicolor/128x128/apps" \
    "$prefix/share/icons/hicolor/256x256/apps" \
    "$prefix/share/icons/hicolor/512x512/apps"

install -m 755 "$src/bin/gannin" "$prefix/bin/gannin"
install -m 644 "$src/share/icons/hicolor/128x128/apps/gannin-gpui-pilot.png" "$prefix/share/icons/hicolor/128x128/apps/gannin-gpui-pilot.png"
install -m 644 "$src/share/icons/hicolor/256x256/apps/gannin-gpui-pilot.png" "$prefix/share/icons/hicolor/256x256/apps/gannin-gpui-pilot.png"
install -m 644 "$src/share/icons/hicolor/512x512/apps/gannin-gpui-pilot.png" "$prefix/share/icons/hicolor/512x512/apps/gannin-gpui-pilot.png"

sed "s|^Exec=gannin |Exec=$prefix/bin/gannin |" \
    "$src/share/applications/gannin-gpui-pilot.desktop" \
    > "$prefix/share/applications/gannin-gpui-pilot.desktop"
chmod 644 "$prefix/share/applications/gannin-gpui-pilot.desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$prefix/share/applications" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$prefix/share/icons/hicolor" 2>/dev/null || true

echo "Installed Gannin to $prefix/bin/gannin"
case ":${PATH:-}:" in
    *":$prefix/bin:"*) ;;
    *) echo "Note: add $prefix/bin to your PATH to run 'gannin' from a terminal." ;;
esac
INSTALL
chmod 755 "$stage/install.sh"

mkdir -p "$(dirname "$out")"
tar -C "$stage_root" -czf "$out" "$bundle_dir"
echo "Bundled $out ($version, build $build, $arch)"
