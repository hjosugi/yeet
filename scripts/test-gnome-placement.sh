#!/usr/bin/env bash
# Real Mutter placement, including the late position change after large text.
# Run from a checkout with GNOME Shell installed. No desktop login required.
set -euo pipefail
binary="$(realpath "${1:-./target/release/yeet}")"
extension="$(dirname "$(realpath "$0")")/../packaging/gnome-shell-extension/yeet@hjosugi.github.io"
version="$(LC_ALL=C gnome-shell --version | awk '{print $NF}')"
work="$(mktemp -d)"
remove_sessions() {
  # A bus-activated service may still be flushing its metadata on exit.
  rm -rf "$work" 2>/dev/null || { sleep .5; rm -rf "$work"; }
}
trap remove_sessions EXIT

for side in right left; do
  home="$work/$side"
  extensions="$home/.local/share/gnome-shell/extensions"
  probe="$extensions/placement@test.local"
  mkdir -p "$probe" "$home/.config/yeet" "$home/run"
  chmod 700 "$home/run"
  cp -R "$extension" "$extensions/"
  printf '{"edge":"%s","language":"japanese"}\n' "$side" > "$home/.config/yeet/settings.json"
  printf '{"uuid":"placement@test.local","name":"Shelf test","description":"Measure frames","shell-version":["%s"]}\n' \
    "${version%%.*}" > "$probe/metadata.json"
  cat > "$probe/extension.js" <<'JS'
import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

export default class PlacementTest extends Extension {
    enable() {
        const settings = new Gio.Settings({schema_id: 'org.gnome.desktop.interface'});
        const left = GLib.getenv('SIDE') === 'left';
        let phase = 0, stable = 0, top;
        this.timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
            Main.overview.hide();
            const windows = global.get_window_actors().filter(a => a.mapped).map(a => a.meta_window);
            const find = title => windows.find(w => w?.get_title() === title);
            const shelf = find('Yeet'), edge = find('Yeet edge');
            if (!shelf || !edge) {
                stable = 0;
                return GLib.SOURCE_CONTINUE;
            }
            if (phase === 3) {
                // Recreate Mutter giving the invisible strip keyboard
                // focus after a map or a change of the active window.
                if (global.display.focus_window === shelf) {
                    phase++;
                    edge.activate(global.get_current_time());
                }
                return GLib.SOURCE_CONTINUE;
            }
            if (phase === 4) {
                if (++stable < 6)
                    return GLib.SOURCE_CONTINUE;
                const focus = global.display.focus_window;
                console.log('Yeet placement after edge activation', focus?.get_title());
                const result = focus === shelf ? '/passed' : '/focus-failed';
                GLib.file_set_contents(GLib.get_home_dir() + result, 'ok');
                this.timer = 0;
                return GLib.SOURCE_REMOVE;
            }
            const area = shelf.get_work_area_for_monitor(shelf.get_monitor());
            const f = shelf.get_frame_rect(), e = edge.get_frame_rect();
            const gap = left ? f.x - area.x : area.x + area.width - f.x - f.width;
            const aligned = gap === 8 && f.y === area.y + Math.floor((area.height - f.height) / 2)
                && e.y === area.y && e.height === area.height && e.width > 0
                && e.x === (left ? area.x : area.x + area.width - e.width)
                && [shelf, edge].every(w => w.is_above() && w.is_on_all_workspaces());
            const scaled = phase === 0 || (phase === 1 ? area.y > top : area.y === top);
            const frame = [phase, f.x, f.y, f.width, f.height, e.x, e.y, e.width, e.height].join(' ');
            if (frame !== this.last)
                console.log('Yeet placement', frame);
            this.last = frame;
            // One correct frame can be followed by a late client configure.
            stable = aligned && scaled ? stable + 1 : 0;
            if (stable < 10)
                return GLib.SOURCE_CONTINUE;
            top ??= area.y;
            stable = 0;
            if (++phase === 3) {
                shelf.activate(global.get_current_time());
                return GLib.SOURCE_CONTINUE;
            }
            settings.set_double('text-scaling-factor', phase === 1 ? 2 : 1);
            return GLib.SOURCE_CONTINUE;
        });
    }
    disable() {
        if (this.timer)
            GLib.Source.remove(this.timer);
    }
}
JS
  # A private bus, keyfile settings and virtual monitor keep this off the user's desktop.
  if ! env -i HOME="$home" XDG_RUNTIME_DIR="$home/run" PATH="$PATH" LANG=C.UTF-8 SIDE="$side" \
    XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=GNOME GSETTINGS_BACKEND=keyfile \
    GIO_USE_VFS=local GTK_A11Y=none GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 WAYLAND_DISPLAY=yeet-test \
    dbus-run-session -- bash -seu -- "$binary" >"$home/test.log" 2>&1 <<'SESSION'
cd "$HOME"
gsettings set org.gnome.shell enabled-extensions "['yeet@hjosugi.github.io','placement@test.local']"
gsettings set org.gnome.shell welcome-dialog-last-shown-version '999'
gsettings set org.gnome.desktop.interface enable-animations false
gnome-shell --headless --no-x11 --wayland-display=yeet-test --virtual-monitor=1500x960 &
shell=$!
cleanup() {
    kill "$shell" ${app:+"$app"} 2>/dev/null || true
    wait "$shell" ${app:+"$app"} 2>/dev/null || true
}
trap cleanup EXIT
for _ in {1..150}; do
    [[ -S "$XDG_RUNTIME_DIR/yeet-test" ]] && break
    sleep .1
done
touch sample-{001..202}.txt
"$1" "$HOME"/sample-*.txt &
app=$!
for _ in {1..200}; do
    kill -0 "$shell" "$app"
    [[ -f passed ]] && exit 0
    [[ -f focus-failed ]] && exit 1
    sleep .1
done
exit 1
SESSION
  then
    echo "GNOME placement failed on the $side edge" >&2
    grep -Ei 'Yeet placement|error|critical|failed' "$home/test.log" | tail -25 >&2 || true
    exit 1
  fi
  echo "GNOME $version, $side edge, 100% → 200% → 100%"
  grep 'Yeet placement' "$home/test.log"
done
