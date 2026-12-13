#!/usr/bin/env bash
# The browser build, reproducibly, into dist/web (#1525): the same source gives the same files
# from any folder. Used by package.sh and by the Reproducible build workflow.
#
# Usage: packaging/web/build.sh
#
# Needs trunk (with wasm-bindgen and wasm-opt of the versions package.yml pins) and the
# wasm32-unknown-unknown target. `cargo` builds with --locked through trunk's own call.
# The folders a build runs in, and Cargo's own, are written into the wasm (panic locations);
# they are mapped to fixed names so where it was built doesn't show.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
command -v trunk >/dev/null || { echo "error: trunk not found (cargo install trunk --locked)" >&2; exit 1; }
# A different tool gives different bytes (the versions package.yml and reproducible.yml pin), so
# a build with another is no proof of anything: warned about, not refused.
pinned() { # <program> <version text it prints>
  if ! command -v "$1" >/dev/null 2>&1; then echo "warning: $1 isn't on PATH (trunk may fetch its own: the bytes may differ from the release's)" >&2
  elif ! "$1" --version 2>/dev/null | grep -qF "$2"; then echo "warning: $1 isn't $2: the bytes will differ from the release's" >&2; fi
}
pinned trunk 0.21.14
pinned wasm-bindgen 0.2.129
pinned wasm-opt version_123
# Handed to cargo one by one (CARGO_ENCODED_RUSTFLAGS, 0x1f between them): a folder may have a space.
read -ra flags <<<"${RUSTFLAGS:-}"
flags+=("--remap-path-prefix=$ROOT=/mailcraft" "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" "--remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup")
# A target folder outside the checkout (CARGO_TARGET_DIR) is written into build-script paths too.
if [ -n "${CARGO_TARGET_DIR:-}" ]; then flags+=("--remap-path-prefix=$CARGO_TARGET_DIR=/target"); fi
encoded="$(IFS=$'\x1f'; printf '%s' "${flags[*]}")"
rm -rf "$ROOT/dist/web"
(cd "$ROOT/apps/mailcraft-web" && CARGO_ENCODED_RUSTFLAGS="$encoded" trunk build --release --locked)
# trunk leaves an empty lock file behind; it is no part of the site.
rm -f "$ROOT/dist/web/.trunk-lock"
# The page starts the app from a script of its own, and has no inline style (the site's CSP).
(cd "$ROOT" && cargo run --locked --quiet -p xtask -- web-externalise dist/web)
