#!/bin/bash
# Build a minimal shared ffmpeg with only what goggles-link needs:
#   encoders: h264_nvenc (NVENC), h264_vaapi (VA-API), libx264 (software)
#   capture/input: x11grab, lavfi; rawvideo pipe in/out
# The full system ffmpeg links ~200 MB of codecs (AV1/HEVC/VP9/opus/…); this
# build is ~5 MB and removes the whole bloat from the self-contained bundle.
#
# Output: target/minimal-ffmpeg/{bin/ffmpeg, lib/…}
# Usage: bash scripts/build-minimal-ffmpeg.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$ROOT/target/ffmpeg-src"
PREFIX="$ROOT/target/minimal-ffmpeg"
HDR_PREFIX="$WORK/ffnvcodec"
FFMPEG_VER="9.1"
FFMPEG_URL="https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VER.tar.xz"

mkdir -p "$WORK"

# 1. NVENC headers (small; needed for h264_nvenc). Pinned to a known-good tag.
if [ ! -d "$WORK/nv-codec-headers/.git" ]; then
    git clone --depth 1 --branch n13.1.15.0 https://github.com/FFmpeg/nv-codec-headers.git \
        "$WORK/nv-codec-headers"
fi
make -C "$WORK/nv-codec-headers" install PREFIX="$HDR_PREFIX" >/dev/null

# 2. ffmpeg source.
if [ ! -d "$WORK/ffmpeg-$FFMPEG_VER" ]; then
    [ -f "$WORK/ffmpeg-$FFMPEG_VER.tar.xz" ] || curl -L -o "$WORK/ffmpeg-$FFMPEG_VER.tar.xz" "$FFMPEG_URL"
    tar xf "$WORK/ffmpeg-$FFMPEG_VER.tar.xz" -C "$WORK"
fi

# 3. configure + build (skip if already installed).
if [ ! -x "$PREFIX/bin/ffmpeg" ]; then
    cd "$WORK/ffmpeg-$FFMPEG_VER"
    export PKG_CONFIG_PATH="$HDR_PREFIX/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
    ./configure \
        --disable-everything \
        --disable-doc --disable-htmlpages --disable-manpages --disable-podpages \
        --disable-autodetect --disable-network \
        --enable-ffmpeg --disable-ffprobe --disable-ffplay \
        --enable-avcodec --enable-avformat --enable-avfilter --enable-swscale --enable-swresample \
        --enable-protocol=file,pipe \
        --enable-demuxer=rawvideo,lavfi \
        --enable-muxer=h264,null,image2 \
        --enable-encoder=h264_nvenc,h264_vaapi,libx264 \
        --enable-decoder=rawvideo,h264,wrapped_avframe \
        --enable-parser=h264 \
        --enable-filter=scale,pad,format,null,fps,testsrc2 \
        --enable-indev=xcbgrab,lavfi \
        --enable-libxcb --enable-libxcb-shm --enable-libxcb-shape --enable-libxcb-xfixes \
        --enable-ffnvcodec --enable-nvenc --enable-vaapi --enable-libx264 --enable-gpl \
        --enable-shared --disable-static --enable-pic \
        --disable-x86asm \
        --extra-cflags="-I$HDR_PREFIX/include" \
        --extra-ldflags="-L$HDR_PREFIX/lib" \
        --prefix="$PREFIX"
    make -j"$(nproc)" -l"$(nproc)"
    make install
fi

echo "Minimal ffmpeg ready: $PREFIX"
"$PREFIX/bin/ffmpeg" -hide_banner -encoders 2>/dev/null | grep -iE "h264_nvenc|h264_vaapi|libx264" || true
