#!/bin/sh
# Builds ci-metrics/ for Xcode: a static library for each architecture being
# built, joined into $BUILT_PRODUCTS_DIR, and its Swift bindings in
# ci-metrics/target/swift. Run by the GanninCIMetrics target (project.yml),
# which provides SRCROOT, ARCHS, BUILT_PRODUCTS_DIR and the deployment target.
set -eu

# Xcode doesn't run scripts in a login shell, so look where rustup, mise and
# Homebrew put cargo.
PATH="$PATH:$HOME/.cargo/bin:$HOME/.local/share/mise/shims:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:/usr/local/bin"
if ! cargo --version > /dev/null 2>&1; then
    echo "error: Gannin needs Rust to build ci-metrics/. Install it from https://rustup.rs."
    exit 1
fi

# cargo and the bindings generator read the manifest from here.
cd "$SRCROOT/ci-metrics"
export MACOSX_DEPLOYMENT_TARGET
export CARGO_TARGET_DIR="$PWD/target"

libs=""
for arch in $ARCHS; do
    case "$arch" in
        arm64) target=aarch64-apple-darwin ;;
        x86_64) target=x86_64-apple-darwin ;;
        *) echo "error: no Rust target for $arch"; exit 1 ;;
    esac
    if ! cargo build --locked --release --lib --features ffi --target "$target"; then
        echo "error: ci-metrics didn't build. If the target is missing: rustup target add $target"
        exit 1
    fi
    libs="$libs $CARGO_TARGET_DIR/$target/release/libgannin_ci_metrics.a"
done

mkdir -p "$BUILT_PRODUCTS_DIR"
# Unquoted: one argument per library.
# shellcheck disable=SC2086
lipo -create $libs -output "$BUILT_PRODUCTS_DIR/libgannin_ci_metrics.a"

generated="$CARGO_TARGET_DIR/swift.new"
rm -rf "$generated"
# shellcheck disable=SC2086
set -- $libs
cargo run --locked --quiet --features bindgen --bin uniffi-bindgen-swift -- \
    "$1" "$generated" --swift-sources --headers --modulemap --modulemap-filename module.modulemap \
    --module-name gannin_ci_metricsFFI

# Only what changed, so Xcode doesn't recompile the bindings on every build.
mkdir -p "$CARGO_TARGET_DIR/swift"
for file in "$generated"/*; do
    out="$CARGO_TARGET_DIR/swift/$(basename "$file")"
    cmp -s "$file" "$out" || cp "$file" "$out"
done
