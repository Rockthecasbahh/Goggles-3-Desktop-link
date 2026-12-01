#!/bin/bash
# Assemble a self-contained goggles-link release into dist/goggles-link/.
#
# The app already prefers bundled tools in <exe>/lib over anything on $PATH
# (see src/paths.rs). This script builds the binary and copies the external
# tools — ffmpeg, adb, gst-launch-1.0 (+ plugins), Xorg (+ dummy driver) — and
# their shared-library dependencies into that lib/ directory, so the user only
# needs this one folder.
#
# Usage: bash scripts/package.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist/goggles-link"
LIB="$DIST/lib"

cargo build --release --manifest-path "$ROOT/Cargo.toml"

rm -rf "$DIST"
mkdir -p "$LIB/gst" "$LIB/xorg"
cp "$ROOT/target/release/goggles-link" "$DIST/"

warned=0

# Core glibc/system libraries that must match the target — never bundle them.
is_core_lib() {
    case "$1" in
        */ld-linux*|*/libc.so*|*/libm.so*|*/libpthread.so*|*/libdl.so*|*/librt.so*|\
        */libresolv.so*|*/libutil.so*|*/libnsl.so*|*/libgcc_s.so*|*/libstdc++.so*|\
        */libz.so*|*/libzstd.so*|*/liblzma.so*|*/libbz2.so*|*/libexpat.so*)
            return 0 ;;
        *) return 1 ;;
    esac
}

# GUI / display / GPU libraries. These are dlopen'd by the app's egui/wgpu window
# and by the host's X11/Wayland/Vulkan stack; bundling a copy can shadow the
# host's own version and break the window or the GPU driver. They are universal
# on any desktop Linux, so leave them to the system.
is_gui_lib() {
    case "$1" in
        */libX11*|*/libxcb*|*/libXext*|*/libXi*|*/libXinerama*|*/libXrender*|\
        */libXfixes*|*/libXau*|*/libXdmcp*|*/libXcomposite*|*/libXdamage*|*/libXrandr*|\
        */libXcursor*|*/libXxf86vm*|*/libXtst*|*/libXss*|*/libXv*|*/libXpm*|*/libXmu*|\
        */libXt*|*/libxshmfence*|*/libXfont*|*/libxkbfile*|\
        */libdrm*|*/libGL*|*/libEGL*|*/libgbm*|*/libGLdispatch*|*/libOpenGL*|*/libGLES*|\
        */libvulkan*|*/libwayland*|*/libxkbcommon*)
            return 0 ;;
        *) return 1 ;;
    esac
}

# True if a library should not be copied into the bundle.
skip_lib() {
    is_core_lib "$1" && return 0
    is_gui_lib "$1" && return 0
    return 1
}

# Copy one binary plus every shared library `ldd` reports for it (except core libs).
bundle_bin() {
    local src="$1" name="$2"
    if [ ! -x "$src" ] && [ ! -f "$src" ]; then
        echo "  ! $name not found — it will be required at run time"
        warned=1
        return
    fi
    cp "$src" "$LIB/$name"
    chmod +x "$LIB/$name"
    ldd "$src" 2>/dev/null | awk '/=> \//{print $3}' | sort -u | while read -r lib; do
        skip_lib "$lib" && continue
        [ -f "$lib" ] && cp -n "$lib" "$LIB/" 2>/dev/null || true
    done
}

echo "== bundling ffmpeg (minimal build) =="
# Prefer the slim ffmpeg built by scripts/build-minimal-ffmpeg.sh; fall back to
# the system ffmpeg only if that build is missing (e.g. no network/toolchain).
FFPREFIX="$ROOT/target/minimal-ffmpeg"
if [ ! -x "$FFPREFIX/bin/ffmpeg" ]; then
    bash "$ROOT/scripts/build-minimal-ffmpeg.sh"
fi
if [ -x "$FFPREFIX/bin/ffmpeg" ]; then
    cp "$FFPREFIX/bin/ffmpeg" "$LIB/ffmpeg"
    chmod +x "$LIB/ffmpeg"
    # ffmpeg's own shared libs (libav*, libsw*) live in the prefix, not $PATH.
    find "$FFPREFIX/lib" -maxdepth 1 -name 'lib*.so*' -exec cp -a {} "$LIB/" \;
    # Remaining (system) deps: x264, va/drm, xcb, … resolved with the prefix visible.
    deps=$(LD_LIBRARY_PATH="$FFPREFIX/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
        ldd "$FFPREFIX/bin/ffmpeg" 2>/dev/null | awk '/=> \//{print $3}' | sort -u)
    while read -r lib; do
        [ -n "$lib" ] || continue
        skip_lib "$lib" && continue
        case "$lib" in "$FFPREFIX"/*) continue ;; esac   # already bundled above
        [ -f "$lib" ] && cp -n "$lib" "$LIB/" 2>/dev/null || true
    done <<< "$deps"
else
    bundle_bin "$(command -v ffmpeg)" "ffmpeg"
    echo "  ! minimal ffmpeg build failed — using system ffmpeg (larger bundle)"
    warned=1
fi

echo "== bundling core tools =="
bundle_bin "$(command -v adb)" "adb"
# The app's own dynamic deps (libusb, libudev) — bundle them too.
ldd "$ROOT/target/release/goggles-link" 2>/dev/null | awk '/=> \//{print $3}' | sort -u | while read -r lib; do
    skip_lib "$lib" && continue
    [ -f "$lib" ] && cp -n "$lib" "$LIB/" 2>/dev/null || true
done

echo "== bundling GStreamer (Wayland capture) =="
GST_LAUNCH="$(command -v gst-launch-1.0 || true)"
if [ -n "$GST_LAUNCH" ]; then
    bundle_bin "$GST_LAUNCH" "gst-launch-1.0"
    GST_PLUGIN_DIR="$(pkg-config --variable=pluginsdir gstreamer-1.0 2>/dev/null || echo /usr/lib/gstreamer-1.0)"
    # Elements used: pipewiresrc, videoconvert, videoscale, videorate, fdsink.
    # GStreamer >= 1.24 merged videoconvert/videoscale into videoconvertscale.
    for p in pipewire coreelements videorate videoconvertscale videoconvert videoscale; do
        [ -f "$GST_PLUGIN_DIR/libgst$p.so" ] && cp "$GST_PLUGIN_DIR/libgst$p.so" "$LIB/gst/" || true
    done
    # The plugin scanner helper is needed to load the plugins.
    GST_SCANNER="/usr/lib/gstreamer-1.0/gst-plugin-scanner"
    [ -x "$GST_SCANNER" ] && cp "$GST_SCANNER" "$LIB/gst/" || true
    # deps of the plugins (e.g. libpipewire), excluding core libs
    for so in "$LIB"/gst/*.so; do
        [ -f "$so" ] && ldd "$so" 2>/dev/null | awk '/=> \//{print $3}' | sort -u | while read -r lib; do
            skip_lib "$lib" && continue
            [ -f "$lib" ] && cp -n "$lib" "$LIB/" 2>/dev/null || true
        done
    done
    # the scanner's own deps (it is a separate binary)
    [ -f "$LIB/gst/gst-plugin-scanner" ] && ldd "$LIB/gst/gst-plugin-scanner" 2>/dev/null | awk '/=> \//{print $3}' | sort -u | while read -r lib; do
        skip_lib "$lib" && continue
        [ -f "$lib" ] && cp -n "$lib" "$LIB/" 2>/dev/null || true
    done
else
    echo "  ! gst-launch-1.0 not found — Wayland capture needs it"
    warned=1
fi

echo "== bundling Xorg (100 Hz virtual display) =="
# The real X server is /usr/lib/Xorg; /usr/bin/Xorg is a SUID wrapper that
# rejects non-console users, so bundle the real binary.
XORG_BIN="/usr/lib/Xorg"
[ -x "$XORG_BIN" ] || XORG_BIN="$(command -v Xorg || true)"
bundle_bin "$XORG_BIN" "Xorg"
bundle_bin "$(command -v xdpyinfo || true)" "xdpyinfo"
if [ -f /usr/lib/xorg/modules/drivers/dummy_drv.so ]; then
    cp /usr/lib/xorg/modules/drivers/dummy_drv.so "$LIB/xorg/"
else
    echo "  ! xf86-video-dummy not found — virtual display needs it"
    warned=1
fi

echo
echo "Self-contained build in: $DIST"
du -sh "$DIST"
if [ "$warned" -eq 1 ]; then
    echo "Note: some optional tools were missing; install them, then re-run this script."
else
    echo "All tools bundled."
fi
