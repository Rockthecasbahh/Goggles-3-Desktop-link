#!/bin/bash
# Package dist/goggles-link into a single AppImage.
# Requires dist/goggles-link to exist (run scripts/package.sh first).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist/goggles-link"
APP="$ROOT/packaging/appdir"
OUT="$ROOT/dist/GogglesLink-x86_64.AppImage"
VERSION="${VERSION:-0.1.0}"

[ -d "$DIST" ] || { echo "error: dist/goggles-link missing — run scripts/package.sh first" >&2; exit 1; }

rm -rf "$APP"
mkdir -p "$APP/usr/bin"

# Binary + deps. The libs live next to the binary (usr/bin/lib) to match the
# app's $ORIGIN/lib rpath and <exe_dir>/lib lookup.
cp "$DIST/goggles-link" "$APP/usr/bin/"
cp -r "$DIST/lib" "$APP/usr/bin/lib"

cp "$ROOT/packaging/icon/goggles-link.png" "$APP/"

cat > "$APP/goggles-link.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Goggles Link
Comment=Mirror your desktop into DJI Goggles 3 over USB
Exec=goggles-link
Icon=goggles-link
Terminal=false
Categories=Utility;Video;
EOF

cat > "$APP/AppRun" <<'EOF'
#!/bin/bash
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
exec "$HERE/usr/bin/goggles-link" "$@"
EOF
chmod +x "$APP/AppRun"

TOOL="$ROOT/packaging/appimagetool-x86_64.AppImage"
[ -f "$TOOL" ] || curl -fL -o "$TOOL" https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-x86_64.AppImage
chmod +x "$TOOL"

# Run appimagetool, falling back to --appimage-extract-and-run when FUSE is
# unavailable (common in containers / CI without /dev/fuse).
if ARCH=x86_64 "$TOOL" "$APP" "$OUT" 2>/dev/null; then
    :
else
    echo "  (retrying without FUSE)"
    ARCH=x86_64 "$TOOL" --appimage-extract-and-run "$APP" "$OUT"
fi
echo "AppImage: $OUT"
