#!/usr/bin/env bash
# Standalone root entry point for the cached native browser installer.
set -eu
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
case "$(uname -s)" in Darwin|Linux) ;; *) printf '%s\n' 'Use install.bat on Windows.' >&2; exit 2;; esac
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
command -v cargo >/dev/null || { printf '%s\n' 'Install Rust/Cargo from https://rustup.rs/ first.' >&2; exit 1; }
cd "$root"
exec cargo run --release --manifest-path "$root/Installers/native/Cargo.toml" -- install-auto --repo-dir "$root" "$@"
