#!/usr/bin/env bash
# Builds the Debian and Ubuntu package with the desktop program: installer/linux.sh VERSION FOLDER_WITH_PROGRAMS
set -euo pipefail
version=$1 bin=$2 here=$(dirname "$0")
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
install -Dm755 -t "$root/usr/bin" "$bin/broc" "$bin/broc-tray"
install -Dm644 -t "$root/usr/share/applications" "$here/broccolino.desktop"
install -Dm644 "$here/../LICENSE" "$root/usr/share/doc/broccolino-client/copyright"
for size in 16 32 48 64 128 256 512; do
  install -Dm644 "$here/icons/$size.png" "$root/usr/share/icons/hicolor/${size}x$size/apps/broccolino.png"
done
mkdir -p "$root/DEBIAN" "$here/output"
# The libraries of the desktop are loaded while the program is starting, so they have to be listed by hand.
cat > "$root/DEBIAN/control" <<END
Package: broccolino-client
Version: $version
Architecture: $(dpkg --print-architecture)
Maintainer: Broccolino <noreply@github.com>
Homepage: https://github.com/damiankozuszek/broccolino
Section: net
Priority: optional
Installed-Size: $(du -ks "$root/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0
Recommends: xdg-utils, libnotify-bin, xdg-desktop-portal, fontconfig
Suggests: fonts-noto-cjk
Description: File synchronization with a server of your own
 The Broccolino client keeps a folder on this computer the same as on the server,
 with an icon in the tray, sharing, previous versions and a trash.
END
dpkg-deb --root-owner-group --build "$root" "$here/output/broccolino-client_${version}_$(dpkg --print-architecture).deb"
