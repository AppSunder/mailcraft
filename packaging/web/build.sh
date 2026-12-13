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
flags="--remap-path-prefix=$ROOT=/mailcraft --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup"
# A target folder outside the checkout (CARGO_TARGET_DIR) is written into build-script paths too.
if [ -n "${CARGO_TARGET_DIR:-}" ]; then flags="$flags --remap-path-prefix=$CARGO_TARGET_DIR=/target"; fi
rm -rf "$ROOT/dist/web"
(cd "$ROOT/apps/mailcraft-web" && RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$flags" trunk build --release --locked)
# trunk leaves an empty lock file behind; it is no part of the site.
rm -f "$ROOT/dist/web/.trunk-lock"
# The page starts the app from a script of its own, and has no inline style (the site's CSP).
(cd "$ROOT" && cargo run --locked --quiet -p xtask -- web-externalise dist/web)
