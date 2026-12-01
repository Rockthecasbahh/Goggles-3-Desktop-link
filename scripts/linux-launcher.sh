#!/bin/bash
# Launcher for Goggles Link (AppImage AppRun and tarball entrypoint).
# On a clean Linux install, automatically installs the one-time udev rule so
# non-root users have read/write access to DJI Goggles 3 over USB (libusb + adb)
# without needing manual terminal commands or running the app as root.
set -u

HERE="$(dirname "$(readlink -f "$0")")"

# Locate the real ELF binary (AppImage layout vs tarball layout).
if [ -x "$HERE/usr/bin/goggles-link" ]; then
    BIN="$HERE/usr/bin/goggles-link"
    export PATH="$HERE/usr/bin:$PATH"
elif [ -x "$HERE/goggles-link.bin" ]; then
    BIN="$HERE/goggles-link.bin"
else
    echo "goggles-link: binary not found next to launcher ($HERE)" >&2
    exit 1
fi

# Skip first-run USB setup for informational flags or when explicitly disabled.
skip_udev=0
if [ "${GOGGLES_LINK_SKIP_UDEV:-0}" = "1" ]; then
    skip_udev=1
else
    for arg in "$@"; do
        case "$arg" in
            -h|--help|-V|--version)
                skip_udev=1
                break
                ;;
        esac
    done
fi

# Ensure ~/.android/adb_usb.ini includes DJI's USB vendor ID (no root needed).
ensure_adb_usb_ini() {
    local home_dir="${HOME:-}"
    [ -n "$home_dir" ] || return 0
    local ini="$home_dir/.android/adb_usb.ini"
    if [ -r "$ini" ] && grep -iqx '[[:space:]]*0x2ca3[[:space:]]*' "$ini" 2>/dev/null; then
        return 0
    fi
    mkdir -p "$home_dir/.android" 2>/dev/null || return 0
    printf '0x2CA3\n' >> "$ini" 2>/dev/null || true
}

# Return 0 if the udev rule is missing OR a connected DJI Goggles 3 USB node is
# not writable by the current user.
needs_udev_setup() {
    local rules_dirs="${GOGGLES_LINK_UDEV_DIRS:-/etc/udev/rules.d /usr/lib/udev/rules.d /lib/udev/rules.d}"
    local found_rule=0
    local d
    for d in $rules_dirs; do
        if [ -d "$d" ] && grep -rqsE 'idVendor.*2ca3' "$d" 2>/dev/null; then
            found_rule=1
            break
        fi
    done
    if [ "$found_rule" -eq 0 ]; then
        return 0
    fi

    # Even if a rule file exists, verify any currently plugged-in goggles node
    # is writable (e.g. rule installed previously without udevadm trigger).
    local vfile devdir bus dev node
    for vfile in /sys/bus/usb/devices/*/idVendor; do
        [ -r "$vfile" ] || continue
        if [ "$(cat "$vfile" 2>/dev/null)" = "2ca3" ]; then
            devdir="${vfile%/idVendor}"
            bus="$(cat "$devdir/busnum" 2>/dev/null)" || continue
            dev="$(cat "$devdir/devnum" 2>/dev/null)" || continue
            node="$(printf '/dev/bus/usb/%03d/%03d' "$((10#$bus))" "$((10#$dev))")"
            if [ -e "$node" ] && [ ! -w "$node" ]; then
                return 0
            fi
        fi
    done
    return 1
}

install_udev_rule() {
    # Inline script so root never needs to read inside a user-only FUSE AppImage mount.
    local cmd
    cmd='set -e
install -d -m 0755 /etc/udev/rules.d
cat > /etc/udev/rules.d/99-dji-goggles.rules << "RULES_EOF"
# DJI Goggles 3 — libusb + adb access for non-root users.
SUBSYSTEM=="usb", ATTR{idVendor}=="2ca3", ATTR{idProduct}=="0020", MODE="0666", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", MODE="0666", TAG+="uaccess"
RULES_EOF
chmod 0644 /etc/udev/rules.d/99-dji-goggles.rules
udevadm control --reload-rules
udevadm trigger --subsystem-match=usb --attr-match=idVendor=2ca3 || true
udevadm trigger --subsystem-match=usb --attr-match=idVendor=18d1 || true
udevadm settle --timeout=3 || true'

    if [ "$(id -u)" -eq 0 ]; then
        /bin/sh -c "$cmd" && return 0
        return 1
    fi

    local rc=1
    if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ] && command -v pkexec >/dev/null 2>&1; then
        echo "goggles-link: first-time USB permission setup (installing /etc/udev/rules.d/99-dji-goggles.rules)..." >&2
        pkexec /bin/sh -c "$cmd"
        rc=$?
        # 0 = installed; 126 = user dismissed the auth dialog (don't re-prompt).
        if [ "$rc" -eq 0 ] || [ "$rc" -eq 126 ]; then
            return "$rc"
        fi
    fi

    # Fallback for terminal/CLI sessions or desktops without a Polkit agent.
    if [ -t 0 ] && command -v sudo >/dev/null 2>&1; then
        echo "goggles-link: first-time USB permission setup (installing /etc/udev/rules.d/99-dji-goggles.rules)..." >&2
        sudo /bin/sh -c "$cmd"
        return $?
    fi

    return "$rc"
}

if [ "$skip_udev" -eq 0 ]; then
    ensure_adb_usb_ini
    if needs_udev_setup; then
        install_udev_rule || true
    fi
fi

exec "$BIN" "$@"
