#!/usr/bin/env bash
set -euo pipefail

image="$(realpath "${1:?Expected a Yeet AppImage}")"
scripts="$(dirname "$(realpath "$0")")"
runtime="$(mktemp -d)"
trap 'rm -rf "$runtime"' EXIT

APPIMAGE_EXTRACT_AND_RUN=1 bash "$scripts/test-layer-shell-smoke.sh" "$image"
mkdir "$runtime/Yeet test"
(cd "$runtime/Yeet test" && env -u APPIMAGE_EXTRACT_AND_RUN "$image" --appimage-extract >/dev/null)
appdir="$runtime/Yeet test/squashfs-root"
test -x "$appdir/usr/libexec/gio-launch-desktop"

# Exercise GIO's PATH lookup even on the build machine, where the absolute
# launcher path compiled into libgio would otherwise hide packaging mistakes.
GIO_LAUNCH_DESKTOP=gio-launch-desktop xvfb-run -a /usr/bin/python3 \
  "$scripts/test-shelf-actions.py" "$appdir/AppRun"
