#!/usr/bin/env bash
# Assemble the self-contained portable Windows bundle from a release build.
#
# Run inside the MSYS2 UCRT64 environment after `cargo build --release`. Both the
# release workflow (to ship the ZIP and feed the Inno Setup installer) and CI (to
# smoke-test the bundle) call this, so the two can never drift. Prints the bundle
# directory name on success.
set -euo pipefail

version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)"
root="yeet-${version}-windows-x64"

rm -rf "$root"
mkdir -p "$root/lib" "$root/share/glib-2.0"
cp target/release/yeet.exe "$root/"
# Copy the UCRT64 DLLs yeet.exe links against.
ldd target/release/yeet.exe | awk '/\/ucrt64\/bin\/.*\.dll/ { print $3 }' | xargs -r -I{} cp {} "$root/"
cp -r /ucrt64/lib/gdk-pixbuf-2.0 "$root/lib/gdk-pixbuf-2.0"
find "$root/lib/gdk-pixbuf-2.0" -name '*.dll.a' -delete
cp -r /ucrt64/share/glib-2.0/schemas "$root/share/glib-2.0/"

# Image loaders are opened at run time, so ldd on yeet.exe does not see what
# they need, such as librsvg for SVG.
for loader in "$root"/lib/gdk-pixbuf-2.0/*/loaders/*.dll; do
  ldd "$loader" | awk '/\/ucrt64\/bin\/.*\.dll/ { print $3 }' | xargs -r -I{} cp {} "$root/"
done

# GTK embeds only part of the symbolic icons it can name. The rest, such as the
# pin and the move grip, come from the Adwaita theme and show as "image
# missing" without it.
mkdir -p "$root/share/icons/Adwaita"
cp /ucrt64/share/icons/Adwaita/index.theme "$root/share/icons/Adwaita/"
cp -r /ucrt64/share/icons/Adwaita/symbolic "$root/share/icons/Adwaita/"
for name in $(grep -rhoE '"[a-z0-9-]+-symbolic"' src | tr -d '"' | sort -u); do
  if [ -z "$(find "$root/share/icons" -name "$name.svg" -print -quit)" ]; then
    echo "bundle-windows: the icon $name is not in the bundle" >&2
    exit 1
  fi
done

# GtkApplication registers on a D-Bus session bus for single-instance argument
# forwarding; on Windows GLib autolaunches that bus by spawning gdbus.exe.
# Without it GIO logs "win32 session dbus binary not found" and the app fails to
# start. The gspawn helpers back GLib process spawning (GAppInfo opening
# files/URIs in the default app). ldd cannot discover these standalone
# executables, so copy them explicitly.
cp /ucrt64/bin/gdbus.exe "$root/"
cp /ucrt64/bin/gspawn-win64-helper.exe "$root/"
cp /ucrt64/bin/gspawn-win64-helper-console.exe "$root/"

# Fail before publishing if the bundle is not self-contained: every non-system
# DLL that any bundled executable needs must also live in the bundle.
missing=0
for exe in "$root"/*.exe; do
  while read -r dll; do
    base="$(basename "$dll")"
    if [ ! -f "$root/$base" ]; then
      echo "bundle-windows: $(basename "$exe") needs $base, which is not bundled" >&2
      missing=1
    fi
  done < <(ldd "$exe" | awk '/\/ucrt64\/bin\/.*\.dll/ { print $3 }')
done
if [ "$missing" -ne 0 ]; then
  echo "bundle-windows: portable bundle is incomplete" >&2
  exit 1
fi

echo "$root"
