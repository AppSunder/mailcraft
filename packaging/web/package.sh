#!/usr/bin/env bash
# Build the browser version and pack it:  $DIST/mailcraft-web-<version>.tar.gz
#
# Usage: packaging/web/package.sh [--skip-build]
#
# Needs: trunk (brew install trunk / cargo install trunk --locked), the wasm32-unknown-unknown
# target, GNU tar. The archive holds a self-contained static site in mailcraft-web-<version>/
# that works from any URL path and inside an <iframe>, with manifest.json (every other file's
# SHA-256) beside the files. The build is reproducible (packaging/web/build.sh) and so is the
# archive: names sorted, owner and times fixed, gzip without a name or time.
# Hosting notes: packaging/web/README.md.
set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"
HERE="$ROOT/packaging/web"

if [[ ${1:-} != "--skip-build" ]]; then
  bash "$HERE/build.sh"
fi

SITE="$ROOT/dist/web"
[[ -f "$SITE/index.html" ]] || { echo "error: $SITE/index.html missing; run without --skip-build" >&2; exit 1; }
# Paths must be relative so the site works under any prefix (public_url = "./" in Trunk.toml).
if grep -Eq '(src|href)="/[^/]' "$SITE/index.html"; then
  echo "error: $SITE/index.html has root-absolute URLs; it would break when served from a sub-path" >&2
  exit 1
fi

NAME="mailcraft-web-$VERSION"
WORK="$CARGO_TARGET_DIR/web-package"
rm -rf "$WORK"
mkdir -p "$WORK/$NAME"
cp -R "$SITE/." "$WORK/$NAME/"
# Sample server configs (MIME type, caching, compression, CSP); harmless where unused.
cp "$HERE/_headers" "$HERE/.htaccess" "$WORK/$NAME/"
cp "$HERE/README.md" "$WORK/$NAME/HOSTING.md"
copy_docs "$WORK/$NAME"
# manifest.json lists every file but itself; the packed archive is unpacked and checked, so a file
# that got into the archive without the manifest (or the other way round) stops the build.
(cd "$ROOT" && cargo run --locked --quiet -p xtask -- web-manifest "$WORK/$NAME" --version "$VERSION")
# One mode for every file, the manifest too, whatever the builder's umask.
find "$WORK/$NAME" -type d -exec chmod 755 {} +
find "$WORK/$NAME" -type f -exec chmod 644 {} +
rm -f "$DIST/$NAME.tar.gz"
(cd "$WORK" && tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --format=gnu -cf - "$NAME" \
  | gzip -9n >"$DIST/$NAME.tar.gz")
CHECK="$WORK/unpacked"
rm -rf "$CHECK"
mkdir -p "$CHECK"
tar -xzf "$DIST/$NAME.tar.gz" -C "$CHECK"
(cd "$ROOT" && cargo run --locked --quiet -p xtask -- web-manifest "$CHECK/$NAME" --version "$VERSION" --check >/dev/null)
rm -rf "$CHECK"
echo "wrote $DIST/$NAME.tar.gz"
ls -lh "$DIST/$NAME.tar.gz"
