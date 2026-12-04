#!/usr/bin/env bash
set -euo pipefail

workspace="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "$workspace/../.." && pwd)"
vault_root="$(cd -- "$repo_root/../.." && pwd)"
manifest="$workspace/Cargo.toml"
target="$workspace/target"
shared="$vault_root/libraries/rust-build/build.sh"
mode=${RUST_BUILD_PROFILE:-build}

case "$mode" in
    dev|build|fast-build|uninstall) ;;
    *) echo "RUST_BUILD_PROFILE must be dev, build, fast-build, or uninstall." >&2; exit 2 ;;
esac

if [ "$mode" = uninstall ]; then
    if [ ! -d "$target" ]; then
        echo "No native Cargo target cache exists."
        exit 0
    fi
    if [ -f "$shared" ]; then
        sh "$shared" --register-cargo-target "$target" --workspace "$workspace"
        sh "$shared" --uninstall --workspace "$workspace" --target-dir "$target"
    else
        "${CARGO:-cargo}" clean --manifest-path "$manifest" --target-dir "$target"
    fi
    echo "Removed only the native CLI Cargo target cache; browser-extension state was preserved."
    exit 0
fi

if [ -f "$shared" ]; then
    sh "$shared" "--$mode" --workspace "$workspace" --target-dir "$target" \
        --package cpo-release --bin cpo-release --no-sync
    if ! sh "$shared" --register-cargo-target "$target" --workspace "$workspace"; then
        echo "Warning: Cargo target was not adopted for shared cache cleanup." >&2
    fi
else
    if [ "$mode" = fast-build ]; then
        echo "fast-build requires the ObsidianNotes libraries/rust-build checkout." >&2
        exit 2
    fi
    if [ "$mode" = build ]; then
        "${CARGO:-cargo}" build --release --manifest-path "$manifest" \
            --target-dir "$target" --bin cpo-release
    else
        "${CARGO:-cargo}" build --manifest-path "$manifest" \
            --target-dir "$target" --bin cpo-release
    fi
fi

case "$mode" in
    dev) profile=debug ;;
    build) profile=release ;;
    fast-build) profile=rust-build-fast-release/release ;;
esac
executable="$target/$profile/cpo-release"
if [ ! -x "$executable" ]; then
    echo "Build succeeded but native CLI is missing or not executable: $executable" >&2
    exit 1
fi
cd "$repo_root"
exec "$executable" "$@"
