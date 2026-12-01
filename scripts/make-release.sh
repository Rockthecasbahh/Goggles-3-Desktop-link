#!/bin/bash
# Build the full release: self-contained folder, tarball, AppImage, checksums.
# Usage: bash scripts/make-release.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"

bash "$ROOT/scripts/package.sh"
bash "$ROOT/scripts/make-appimage.sh"

cd "$DIST"
tar -czf "GogglesLink-linux-x86_64.tar.gz" goggles-link
sha256sum GogglesLink-linux-x86_64.tar.gz GogglesLink-x86_64.AppImage > SHA256SUMS.txt

echo
echo "Release artifacts in $DIST:"
ls -la "$DIST"
