#!/bin/bash
# Build LTS-compatible Linux release artifacts (GLIBC 2.36 / Debian 12+)
# inside a rust:1-bookworm Docker container so the resulting AppImage and
# tarball run on Debian 12/13, Ubuntu 24.04 LTS+, Linux Mint 22+, Fedora 38+,
# Arch, CachyOS, SteamOS, Bazzite, etc.
#
# Usage: bash scripts/build-linux-lts.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

docker run --rm --network=host \
    -v "$ROOT:/src:ro" \
    -v "$ROOT/dist:/out" \
    -v "${HOME}/.cargo/registry:/usr/local/cargo/registry" \
    rust:1-bookworm bash -euo pipefail -c '
export DEBIAN_FRONTEND=noninteractive
# Switch Debian apt sources to HTTPS (works even when outbound HTTP :80 is blocked)
for f in /etc/apt/sources.list /etc/apt/sources.list.d/*.sources; do
    [ -f "$f" ] && sed -i "s|http://|https://|g" "$f"
done
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
    pkg-config xz-utils file \
    libudev-dev libx11-dev libxcb1-dev libxcb-shm0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libxkbcommon-dev libwayland-dev libgl-dev libegl-dev \
    libx264-dev libva-dev libdrm-dev \
    adb gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-pipewire \
    libpipewire-0.3-modules libspa-0.2-modules libgstreamer1.0-dev \
    xserver-xorg-core xserver-xorg-video-dummy x11-utils

# Copy source to native ext4/overlayfs inside container (avoids exFAT issues)
mkdir -p /build
cp -a /src/Cargo.toml /src/Cargo.lock /src/build.rs /src/.cargo /src/src /src/scripts /src/udev /src/vendor /src/packaging /build/
chmod +x /build/scripts/*.sh /build/packaging/appimagetool-x86_64.AppImage 2>/dev/null || true

cd /build
bash scripts/make-release.sh

# Copy finished LTS artifacts back to host dist/ atomically (avoids ETXTBSY if old AppImage is running)
cp /build/dist/GogglesLink-x86_64.AppImage /out/.GogglesLink-x86_64.AppImage.new
chmod +x /out/.GogglesLink-x86_64.AppImage.new
mv -f /out/.GogglesLink-x86_64.AppImage.new /out/GogglesLink-x86_64.AppImage
cp /build/dist/GogglesLink-linux-x86_64.tar.gz /out/.GogglesLink-linux-x86_64.tar.gz.new
mv -f /out/.GogglesLink-linux-x86_64.tar.gz.new /out/GogglesLink-linux-x86_64.tar.gz

echo "=== LTS GLIBC check ==="
objdump -T /build/target/release/goggles-link | grep -oE "GLIBC_[0-9.]+" | sort -Vu | tail -n 5
'

(
    cd "$ROOT/dist"
    files=()
    [ -f GogglesLink-Setup.exe ] && files+=(GogglesLink-Setup.exe)
    files+=(GogglesLink-x86_64.AppImage GogglesLink-linux-x86_64.tar.gz)
    sha256sum "${files[@]}" > SHA256SUMS.txt
)

echo
echo "Updated LTS release artifacts in $ROOT/dist:"
ls -lh "$ROOT/dist/GogglesLink-x86_64.AppImage" "$ROOT/dist/GogglesLink-linux-x86_64.tar.gz"
cat "$ROOT/dist/SHA256SUMS.txt"
