# Yeet on GNOME

Yoink's premise is that the shelf is never buried by the window you are dragging
from. On GNOME that guarantee needs help, because Mutter implements neither
`wlr_layer_shell_v1` nor any other way for a Wayland client to raise or place
its own surfaces.

Yeet therefore picks a backend at start-up, before GTK opens a display.

| Session | Backend | How the shelf stays on top |
| --- | --- | --- |
| wlroots (sway, Hyprland, river) | `LayerShell` | `wlr_layer_shell_v1` overlay surfaces |
| GNOME with the Yeet extension | `ShellExtension` | The extension calls `make_above()` and places the windows |
| GNOME without it | `X11` | Runs through XWayland: `_NET_WM_STATE_ABOVE` shelf, `_NET_WM_WINDOW_TYPE_DOCK` edge strips |
| X11 session | `X11` | The same, natively |
| Anything else | `Plain` | Ordinary window; other windows can cover it |

Mutter is a conforming EWMH window manager for X11 clients even though it
implements none of those hints for Wayland ones, which is what makes the
XWayland path work with no setup at all.

Override the choice with `YEET_BACKEND=layer-shell|x11|extension|plain`, and
trace the desktop integration with `YEET_DEBUG=1`.

## The GNOME Shell extension

The extension is optional. Its advantage over the XWayland fallback is that Yeet
stays a native Wayland client, so it renders sharply on fractionally scaled
monitors — XWayland windows are upscaled by the compositor and look soft at,
for example, 150%.

The Nix package has included the matching extension since v0.7.8. If GNOME Shell
searches your installed profile's `share` directory and you have no older
per-user installation, skip the zip and follow the login and enable steps
below. A one-off `nix run` does not install the extension.

For other installations, each [release](https://github.com/hjosugi/yeet/releases)
since v0.7.7 includes a separate zip for GNOME Shell 45–51. Install or replace
it under your own account when you update Yeet.

```sh
version=0.7.14
base="https://github.com/hjosugi/yeet/releases/download/v${version}"
archive="yeet-${version}-linux-gnome.shell-extension.zip"
curl -fLO "$base/$archive"
curl -fLO "$base/SHA256SUMS-linux.txt"
grep -F "  $archive" SHA256SUMS-linux.txt | sha256sum -c - &&
  gnome-extensions install --force "$archive"
```

Log out and back in so GNOME Shell loads the new files. Then enable the
extension, check that its state is active and restart Yeet.

```sh
gnome-extensions enable yeet@hjosugi.github.io
gnome-extensions info yeet@hjosugi.github.io
```

For a source checkout, copy
`packaging/gnome-shell-extension/yeet@hjosugi.github.io` to
`~/.local/share/gnome-shell/extensions/` instead of installing the zip.

Yeet detects the extension through
GSettings (`org.gnome.shell enabled-extensions`) and stays on Wayland instead of
switching to XWayland.

## Quick checks

From a source checkout on a system with GNOME Shell, run
`bash scripts/test-gnome-placement.sh ./target/release/yeet` after building.
It checks both edges with 202 items at 100%, 200% and 100% text size.
It also checks that the edge strip gives keyboard focus back. The private
headless session leaves your display and settings unchanged.

Use disposable files on one filesystem. Try the text checks both with
the updated extension and with it disabled. Restart Yeet after switching.

1. Maximize Files, open the shelf with `yeet --toggle` and click back in
   Files. The shelf should stay above it at the chosen edge. Hide and
   reopen it, then try again at your usual display scale. With the
   extension enabled, restart Yeet, increase text size to 200% and return
   to 100%. On either side, the shelf should stay vertically centered
   below the top bar with a gap for the active edge. Without the extension,
   click the edge near the bottom of the screen. Hide the shelf with Esc
   and click the same spot again. It should still open.
2. Select a line such as “明日の予定 – café 🍵” in Firefox on Wayland. Drag
   it to the screen edge, then onto the shelf. Drag the new row into a
   text box. The whole line should appear exactly once. Click the text
   box before continuing to type, as focus can stay on the shelf.
   Drop an image into a plain text box, then reopen the shelf at the edge
   and drag a text selection again. The image should still be there.
3. Drag a test folder from the shelf into Files. The original should
   remain, whether the source directory is open or closed. Try a fresh
   folder with Shift held before you start dragging to allow a move.
   Cancel another drag with Esc. Both the original and its shelf row
   should remain. If you cancel a file conflict after Files accepts a drop,
   click **Undo** on the shelf. If it hid, use `yeet --toggle` and Ctrl+Z.
4. Put two test files on the shelf. Pin one, rename it in Files and check
   its new name on the shelf. Move it to the Trash. The other file should
   still be usable. Within five minutes of its removal, undo the deletion
   in Files and press Ctrl+Z on the shelf. The renamed file should return with its pin.
   Pinning keeps the row after a drag. It does not back up the file.
5. Drag a linked picture from Firefox to the shelf. Pin it and choose
   **Copy source link** from its context menu. Paste into an unsent draft,
   then drag the picture to the attachment area. Save and reopen the draft.
   Check for a PNG you can view and the page address in the message body.
   Drag a plain link from the same page. It should still be a link.
   Try another picture without pinning. Leave Yeet running and wait over
   five minutes before saving the draft. Check the attachment still opens.
6. With several items and no pins, select two. Press Shift+F10, then Esc.
   Both should stay selected. Select just one, click **Clear unpinned**
   and click **Restore to shelf** in the center. Repeat. Dragging the
   selected row should still pick up one item. Cancel with Esc.
7. Pin two items. Turn off **Restore shelf at launch** and restart. Add a new test item
   to the empty shelf. Turn restore back on. The new item and your old
   pins should all be there now and after the next restart.
8. Add two revisions of a picture from the same folder. Select the first
   and press Ctrl+C. Hide the shelf, click in a text editor, then click
   the screen edge. Open the second picture with Space, press Ctrl+C and
   press Esc twice. Paste straight into the editor with Ctrl+V. Check that
   the path is for the second picture. Back on
   the shelf, right-click it and choose **Reveal in file manager**. Files
   should select the second picture and the shelf should get out of the way.
9. With the extension off, use the grip to move the shelf near the right
   edge of a wide display. Hide it, switch to a narrower display and open it
   with `yeet --toggle`. The whole shelf should fit. Click the grip without
   moving it, then hide the shelf. Back on the wide display, `yeet --toggle`
   should restore your chosen position. Drag it somewhere else and release.
   Reopen the shelf and check that it remembers the new position.
   Leave a pin on the shelf and hide it. Start dragging a link from
   Firefox. With **Show while dragging** on, the shelf should appear at
   the chosen screen edge. Cancel and release. The shelf should disappear.
   Reopen it with `yeet --toggle` and repeat. This time it should stay
   open at the saved position. The pin should survive both cancellations.
   Tab to the grip and press Left. Check that the entire shelf moves.
   Tab to the list and press Down. Only the selection should change.
10. Copy two lines including Japanese text and an emoji. Focus the shelf
    and press Ctrl+V. Press Space, select just the first line and drag it
    over a Firefox text box. Press Esc before releasing. The box should
    stay empty and the preview should stay open. Repeat without Esc and
    check that the text matches exactly. The original note should still
    contain both lines.
11. With the extension off, drag a pinned file to a short Files window,
    cancel with Esc, then repeat and let Files copy it. Drag two different
    links from Firefox to the shelf. Check their names and addresses. In a
    taller Firefox window, drop a link into the bottom of a text area below
    the height of Files. The full URL should appear once. Repeat with the
    other link, then try a selected passage from a preview.
12. In a disposable profile, make the shelf storage directory read-only.
    Try removing two selected files and adding a photo. Check the failure
    notice, the selection and the saved shelf. Restore write access and
    retry. Repeat with the settings directory and **Show while dragging**.
    A failed save should leave the switch at its previous value. Try the
    last setting at double text size and read the error without scrolling.
13. At the end of a long list, select a passage and a link together.
    Press Tab, Shift+Tab, then Ctrl+C. Paste into a text field and check
    for both the passage and the original URL. Place the pointer on the
    last pin and copy again. Click twice without moving. Repeat after
    waiting five seconds for the confirmation at the top to disappear.
    Only that pin should change and it should end up as it started.
    Repeat with text and a local file selected at double text size.

## Global shortcut

GNOME has no way for an application to grab a key directly, so the shortcut goes
through the XDG GlobalShortcuts portal. Two details are specific to GNOME:

- The portal identifies a non-sandboxed application by the systemd unit its
  process lives in. A Yeet started from a terminal inherits the terminal's unit
  and the portal answers `An app id is required`. Yeet moves itself into a
  transient `app-io.github.hjosugi.Yeet-<pid>.scope` before talking to the
  portal, so a terminal launch works like a desktop-file launch.
- GNOME parses the preferred trigger with GTK's accelerator parser
  (`<Control><Alt>y`) rather than the specification's syntax (`CTRL+ALT+y`), and
  silently leaves the shortcut unbound when parsing fails. Yeet sends whichever
  syntax the running desktop understands.

The binding appears in Settings → Keyboard once it is registered. Yeet never
calls `ListShortcuts` on GNOME: it answers with an empty list and then stops
answering `BindShortcuts` on that session altogether.

## Notification area

A stock GNOME session runs no StatusNotifierWatcher, so there is no tray icon
until an AppIndicator extension is installed. Yeet reports this once and keeps
running; if a watcher appears later it registers the icon without a restart.

Summon the shelf with `Ctrl+Alt+Y`, by dragging a file against the screen edge,
or with `yeet --toggle`.
