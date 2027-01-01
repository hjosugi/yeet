#!/usr/bin/env bash
# Exercise the release of the mouse button itself. Calling restore_last()
# directly misses GTK tearing down the controller of the clicked widget.
set -euo pipefail

binary="$(realpath "${1:-./target/release/yeet}")"
if [[ "${2:-}" != --isolated ]]; then
  unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
  export XDG_CURRENT_DESKTOP=X11 XDG_SESSION_TYPE=x11
  # At this height the second row has too little space above or below
  # for the full context menu. It must remain open and usable.
  exec xvfb-run -a -s "-screen 0 640x480x24" dbus-run-session -- bash "$0" "$binary" --isolated
fi

work="$(mktemp -d)"
pid=""
cleanup() {
  if [[ -n "$pid" ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT
export HOME="$work" XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data"
export XDG_RUNTIME_DIR="$work" XDG_CACHE_HOME="$work/cache" XDG_STATE_HOME="$work/state"
export YEET_BACKEND=x11 GDK_BACKEND=x11 GSK_RENDERER=cairo GTK_A11Y=none
export GSETTINGS_BACKEND=memory LC_ALL=C.UTF-8 G_DEBUG=fatal-criticals
state="$XDG_DATA_HOME/yeet/shelf.json"
printf 'one\n' > "$work/first.txt"
printf 'two\n' > "$work/写真.txt"
"$binary" "$work/first.txt" "$work/写真.txt" &
pid=$!

wait_for_state() {
  local expected="$1"
  for _ in {1..100}; do
    kill -0 "$pid"
    if [[ -f "$state" ]] && cmp -s "$expected" "$state"; then
      return
    fi
    sleep .05
  done
  echo "Shelf did not reach $(basename "$expected") on cycle $cycle" >&2
  cat "$state" >&2
  exit 1
}

if ! window="$(timeout 30s xdotool search --sync --onlyvisible --name '^Yeet$' | head -1)"; then
  echo "No shelf window appeared." >&2
  xdotool search --name '.*' getwindowname %@ >&2 || true
  exit 1
fi
xdotool windowfocus --sync "$window"
sleep .4
grep -q 'first.txt' "$state"
grep -q '写真.txt' "$state"
cp "$state" "$work/original"
mapfile -t paths < <(grep '"path"' "$work/original")
expect_one_row() {
  local keep="$1"
  for _ in {1..100}; do
    if [[ "$(grep -c '"id"' "$state")" == 1 ]] && grep -Fq "${paths[$keep]}" "$state"; then
      return
    fi
    sleep .05
  done
  echo "Expected only row $keep to remain after $cycle" >&2
  cat "$state" >&2
  exit 1
}

printf '[]' > "$work/empty"
geometry="$(xdotool getwindowgeometry --shell "$window")"
width="$(sed -n 's/^WIDTH=//p' <<<"$geometry")"
height="$(sed -n 's/^HEIGHT=//p' <<<"$geometry")"
# Under Xvfb, GTK maps both menus and tooltips as separate windows. Keep
# the pointer still long enough to catch a tooltip obscuring the menu.
xdotool mousemove --window "$window" "$((width/2))" "$((height/2))"
baseline="$(xdotool search --onlyvisible --pid "$pid")"
popup_windows() {
  xdotool search --onlyvisible --pid "$pid" | grep -Fvx "$baseline" || true
}
xdotool mousemove --window "$window" 110 112 click 3
sleep 1.5
menu="$(popup_windows)"
if [[ ! "$menu" =~ ^[0-9]+$ ]]; then
  echo "Expected only the row menu above the shelf, without a tooltip." >&2
  exit 1
fi
# The bottom line can be the only place that distinguishes two revisions.
# A menu opened near the top of the row must leave that line readable.
row_y=$(( $(sed -n 's/^Y=//p' <<<"$geometry") + 122 ))
menu_geometry="$(xdotool getwindowgeometry --shell "$menu")"
menu_y="$(sed -n 's/^Y=//p' <<<"$menu_geometry")"
menu_height="$(sed -n 's/^HEIGHT=//p' <<<"$menu_geometry")"
if (( menu_y <= row_y && row_y < menu_y + menu_height )); then
  echo "The menu covered the filename of the chosen row." >&2
  exit 1
fi
# Reach the last action even if it starts below the visible area.
cycle="remove from the second row menu"
xdotool key Down Down Down Down Return
expect_one_row 0
xdotool key ctrl+z
wait_for_state "$work/original"
xdotool mousemove --window "$window" "$((width/2))" "$((height/2))"
sleep .4
# Dismissing a row menu or copying from it must preserve the whole
# selection. Delete makes the actual selection observable in shelf.json.
for close in Escape Return; do
  cycle="menu-$close"
  xdotool key Home shift+Down shift+F10
  sleep .3
  xdotool key "$close"
  sleep .4
  xdotool key Delete
  wait_for_state "$work/empty"
  xdotool key ctrl+z
  wait_for_state "$work/original"
  sleep .2
done
# A visible filename tooltip can be queried synchronously when changing
# the selection count. Exercise that callback before clearing anything.
xdotool key Home
xdotool mousemove --window "$window" 110 128
sleep 1.5
if [[ ! "$(popup_windows)" =~ ^[0-9]+$ ]]; then
  echo "The filename tooltip did not return after closing the menu." >&2
  exit 1
fi
xdotool key Down
kill -0 "$pid"
xdotool mousemove --window "$window" "$((width/2))" "$((height/2))"
for cycle in {1..8}; do
  xdotool key ctrl+a Delete
  wait_for_state "$work/empty"
  sleep .15
  xdotool mousemove --window "$window" "$((width/2))" "$((height/2))" click 1
  wait_for_state "$work/original"
  sleep .15
done
# Clearing with a single row selected should not select the entire shelf
# on restore. Delete must still remove only that one row.
# Exercise both boundaries. When the focused row is already at the edge,
# moving to it must still collapse the selection.
for key in Home Up End Down; do
  cycle="selection-$key"
  case "$key" in
    Home|Up) focus=Home; keep=1 ;;
    End|Down) focus=End; keep=0 ;;
  esac
  xdotool key "$focus" ctrl+a "$key"
  sleep .1
  xdotool mousemove --window "$window" "$((width-28))" "$((height-28))" click 1
  wait_for_state "$work/empty"
  sleep .2
  xdotool mousemove --window "$window" "$((width/2))" "$((height/2))" click 1
  wait_for_state "$work/original"
  sleep .15
  xdotool key Delete
  expect_one_row "$keep"
  xdotool key ctrl+z
  wait_for_state "$work/original"
  sleep .15
done

cycle="restore-pin"
# Undo must not leave a shorter viewport hiding the second line of the pin.
xdotool key Home
xdotool mousemove --window "$window" "$((width-75))" 70 click 1
sleep .3
grep -q '"pinned": true' "$state"
touch "$work"/report-{01..12}.txt
"$binary" "$work"/report-*.txt
sleep .5
[[ "$(grep -c '"id"' "$state")" == 14 ]]
cp "$state" "$work/long"
menu_position() {
  sleep .6
  xdotool key shift+F10
  sleep .3
  # The menu is anchored to the focused row, so comparing Y also works
  # with GTK themes that put the menu above it.
  xdotool getwindowgeometry --shell "$(popup_windows)" | sed -n 's/^Y=//p'
  xdotool key Escape
  sleep .3
}
pin_position() {
  xdotool mousemove --window "$window" "$((width-55))" 23 click 1
  menu_position
}
first="$(pin_position)"
xdotool key Home
xdotool mousemove --window "$window" "$((width-28))" "$((height-28))" click 1
sleep .4
[[ "$(grep -c '"id"' "$state")" == 1 ]]
xdotool key ctrl+z
wait_for_state "$work/long"
sleep .4
restored="$(pin_position)"
echo "Pin position $first -> $restored"
if [[ -z "$first" || "$first" != "$restored" ]]; then
  echo "Jumping to the same pin after Undo shifted its row." >&2
  exit 1
fi
xdotool key Home
top="$(menu_position)"
for key in Next Next Prior; do
  xdotool key "$key"
  position="$(menu_position)"
  if [[ -z "$top" || "$position" != "$top" ]]; then
    echo "Paging clipped the focused row after $key ($top -> $position)." >&2
    exit 1
  fi
done

# Do not send an intended Undo to the document behind the shelf when the
# pointer is already on the restore button at the five-second timeout.
cycle="hover-restore"
# Return the pointer immediately, before GTK has necessarily laid out
# Restore. A second motion after waiting would hide a missed hover.
xdotool key ctrl+a
xdotool key --delay 1 Delete mousemove --window "$window" "$((width/2))" "$((height/2))"
wait_for_state "$work/empty"
sleep 5.5
assert_restore_visible() {
  if ! xdotool search --onlyvisible --name '^Yeet$' | grep -Fxq "$window"; then
    echo "Shelf hid while $1 over Restore." >&2
    xdotool getmouselocation >&2
    exit 1
  fi
}
assert_restore_visible hovering
# A press that crosses the extended timeout must still complete on release.
xdotool mousedown 1
sleep 5
assert_restore_visible pressing
xdotool mouseup 1
wait_for_state "$work/long"

# XWayland may retain the last pointer position when it jumps to a native
# Wayland window. Hover alone must not keep an empty shelf around forever.
cycle="idle-restore"
xdotool key ctrl+a Delete
wait_for_state "$work/empty"
sleep .2
xdotool mousemove --window "$window" "$((width/2+4))" "$((height/2))"
sleep 10.6
if xdotool search --onlyvisible --name '^Yeet$' | grep -Fxq "$window"; then
  echo "An idle pointer kept the empty shelf open after the extra Undo interval." >&2
  exit 1
fi
"$binary" --toggle
timeout 5s xdotool search --sync --onlyvisible --name '^Yeet$' >/dev/null
xdotool windowfocus --sync "$window"
xdotool key ctrl+z
wait_for_state "$work/long"
kill -0 "$pid"
echo "Repeated Undo preserved the process, files, shelf order and original selection."
