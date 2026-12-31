# Windows behavior and verification

GTK 4's Win32 backend offers other applications no file list when dragging, and
cannot read theirs on a drop, so Yeet talks to OLE itself
(`src/platform/win32_dnd.rs`): `SHDoDragDrop` to drag off the shelf, its own
`IDropTarget` to receive, and the OLE clipboard. A drop may carry a file list,
virtual files (mail attachments, files inside a ZIP folder), a link, text or an
image. Virtual files and images are saved as copies Yeet owns, and so are files
another program hands over from the temporary folder (Firefox does this with a
dragged picture, and removes the file afterwards). A path that goes through a
junction, symbolic link, `subst` or mapped drive is kept as it was named, so
dragging the item on moves what was shelved and not what it points to. Set
`YEET_DEBUG` to print the formats each drop offers. Topmost tool-window styles
come from the `windows` crate.

The global shelf shortcut uses `RegisterHotKey` on a message-only window of
Yeet's own, because GTK does not pass thread messages on. Its configurable
default is Ctrl+Alt+Y, and pressing the active shortcut twice quickly captures
the clipboard. Per-user autostart uses the standard `HKCU` Run key and is
controlled in Settings. Code signing still requires a real certificate.

Shelved originals are followed by file ID, looked up once a second, instead of
by directory monitors: a monitor holds its folder open, and Windows then refuses
to rename, move or delete any folder above it. Files on network locations are
not polled. A file sent to the Recycle Bin leaves the shelf and can be restored
with the shelf's undo button after it is put back.

Yeet spawns no helper process during a launch. The light/dark setting is read
with `RegGetValueW` and the autostart entry is written with `RegSetValueExW`,
rather than by running `reg.exe`: release builds are GUI-subsystem, so every
console child gets a console window of its own, and the theme read happens on
every realize and map of the shelf and of each edge strip. Running it as a
process flashed roughly ten console windows across a single launch. The only
process Yeet still starts is `pdftoppm` for a PDF preview, created with
`CREATE_NO_WINDOW`.

Both the shelf and edge strips set `WS_EX_TOPMOST` and are placed with
`SetWindowPos(HWND_TOPMOST)`. The shelf reapplies those flags whenever it is
mapped, so hiding and showing it from the CLI cannot demote it below ordinary
windows. GTK 4 rebuilds extended styles on ordinary Win32 toplevels and removes
`WS_EX_TOOLWINDOW`; Yeet subclasses each native window and preserves its
tool-window/topmost bits across `WM_STYLECHANGING`, with `WS_EX_NOACTIVATE`
preserved on edge strips.

Windows CI launches the assembled portable bundle with an isolated profile and
clean `PATH`, adds a real file so the shelf maps, and enumerates its native
windows. It posts `WM_HOTKEY` to the shortcut window and requires the shelf to
hide and show. The test requires one visible shelf and one visible edge strip per
reported monitor; it checks their dimensions and requires `WS_EX_TOPMOST` plus
`WS_EX_TOOLWINDOW`, with `WS_EX_NOACTIVATE` on every edge. This catches missing
runtime files and regressions in the native topmost setup before release.

The same test then starts a second instance with `--hidden` and an empty shelf,
and drives summon on drag through the exact event Yeet watches for: it creates
a top-level window of class `SysDragImage` in its own process, requires the
shelf to appear with its topmost tool-window styles and without any Yeet window
becoming the foreground window, then destroys that window and requires the
unused shelf to go away again. A top-level window of any other class must not
reveal the shelf. This proves the event hook, the reveal and the put-back on a
real Windows session. It does not simulate Win+D, fullscreen transitions,
display hotplug or a real OLE drag from Explorer, a browser or Office, so the
corresponding real-machine checks below still apply.

The platform-neutral drag completion policy is covered by the library test
suite on Windows and Linux. A cancelled drag or a drag with no accepted copy or
move effect retains every item. An accepted effect dismisses unpinned shelf
entries; pinned entries stay on the shelf. A drag containing any pinned entry
offers copy only, preventing a target from moving a pinned file out from under
its saved shelf entry. Unpinned drags offer both copy and move. Explorer moves
by default on the same drive and copies with Ctrl held, and a move the target
reports only through the data object's performed effect still counts as
accepted.

Summon on drag (`summon_on_drag`, on by default) reveals the shelf as soon as a
drag begins anywhere, rather than when the drag reaches the edge strip. Windows
publishes no drag hook by that name, so Yeet watches for the drag image
instead: `IDragSourceHelper` creates a `SysDragImage` top-level window for the
length of an OLE drag, and an out-of-context `SetWinEventHook` over
`EVENT_OBJECT_CREATE`/`EVENT_OBJECT_DESTROY` reports it being created and
destroyed. Out-of-context means no DLL of Yeet's is loaded into the observed
application; `WINEVENT_SKIPOWNPROCESS` means dragging an item off the shelf is
never mistaken for a reason to show it. Every event that is not a top-level
window is rejected on two integer comparisons before anything else happens, and
a source that draws no drag image simply falls back to the edge strip. Nothing
about the drag's contents is read until it is dropped on the shelf.

The notification-area icon is implemented directly with `Shell_NotifyIconW`.
Its tooltip includes the current shelf item count, left-click toggles the shelf,
and its menu exposes Show/Hide, Capture Clipboard, Clear, Settings, and Quit. It
also registers for the `TaskbarCreated` message so Explorer restarts can recreate
the icon.

Settings validates and normalizes global shortcuts before registration. A
runtime change first releases the active shortcut and tries the new one. If
Windows or another application already owns it, Yeet shows a conflict error and
tries to restore the previous shortcut; the error explicitly says when that
rollback also fails. The WM_HOTKEY callback is retained during re-registration,
so double-press clipboard capture follows the newly registered shortcut.

## Release checklist

Run on both Windows 10 and Windows 11, without administrator elevation.
Windows-target compilation and CI do not replace these runtime checks; the
following tray, hotkey, focus, and installer checks remain real-machine work.

- Explorer → edge strip → shelf works for one file, many files and a folder.
- A file inside a ZIP folder, a mail attachment, a browser image (Firefox and a
  Chromium browser) and selected text all drop onto the shelf.
- A browser accepts a shelved file as an upload and a snippet in a text box.
- A folder above a shelved file can still be renamed in Explorer.
- Starting a drag in Explorer reveals the shelf without going near the strip,
  and the same holds for a browser, Office and the desktop. Repeat with
  *Show while dragging* off to confirm the strip is still the trigger.
- A drag that is cancelled or dropped elsewhere leaves no shelf behind; a drag
  dropped on the summoned shelf leaves the shelf up with the item on it.
- Dragging an item off the shelf does not re-summon the shelf.
- Shelf → Explorer and Desktop offers copy/move and honors Ctrl/Shift.
- Cancel with Esc and drop on an invalid target both retain the shelf item.
- Browser upload, Office, Slack and Discord accept a dragged local file.
- UNC paths, paths longer than 260 characters and available OneDrive files
  survive the shelf round trip.
- A strip exists on every monitor and opens the shelf on that monitor.
- Moving between 100%, 125%, 150% and 200% monitors stays crisp and correctly
  positioned; display hotplug recreates the strips.
- The shelf and strip have no taskbar buttons. Entering the strip during a drag
  does not take focus away from the source.
- The shelf and every edge strip remain above ordinary windows. Hide/show,
  shortcut toggles, focus changes and display changes do not demote them.
- No console window appears at any point during a launch, while toggling
  autostart in Settings, or while previewing a PDF.
- The notification-area tooltip tracks the shelf item count, left-click toggles
  the shelf, and every menu action performs the labeled operation.
- Restarting Explorer recreates one working notification-area icon; quitting
  Yeet removes it.
- Ctrl+Alt+Y works by default. A valid replacement works immediately, the old
  shortcut stops firing, and double-press clipboard capture follows the new
  shortcut.
- Invalid shortcut text is rejected in Settings. Registering a shortcut already
  owned by another application shows a conflict, leaves the previous shortcut
  active after rollback, and clearly reports the rare rollback-failure case.
- `yeet --toggle` forwards to the running instance.
- Portable zip and Inno Setup install/uninstall pass on a clean user account.

## GTK runtime helpers in the portable bundle

`GtkApplication` registers on a D-Bus session bus for single-instance argument
forwarding (`yeet --toggle`, `yeet FILE...`). On Windows GLib autolaunches that
bus by spawning `gdbus.exe`; when the helper is missing GIO logs
`win32 session dbus binary not found` and Yeet fails to start. `ldd` only reports
the DLLs `yeet.exe` links against, so the release bundling step copies the
standalone helper executables explicitly. The portable ZIP and installer ship
`gdbus.exe` plus the GLib `gspawn` helpers (`gspawn-win64-helper.exe`,
`gspawn-win64-helper-console.exe`) next to `yeet.exe`. When assembling a bundle
by hand, copy those three files from the GTK runtime's `bin` directory alongside
`yeet.exe`, otherwise the application will not launch.

That failure used to be invisible: the GIO message goes to a stderr the GUI
subsystem does not connect to anything. Yeet now copies GTK and GLib warnings,
and any Rust panic, into `%LOCALAPPDATA%\hjosugi\Yeet\data\yeet.log`, and
shows the first failure of a run in a message box. Check that file first for
any launch that appears to do nothing; `yeet --help` prints its path. A launch
that leaves the file empty never reached Yeet's own code, which means the GTK
DLLs themselves could not be loaded.

## Integrity-level limitation

Windows User Interface Privilege Isolation blocks OLE drag-and-drop across
integrity levels. A normal Yeet process cannot receive a drag from an elevated
Explorer/application, and an elevated Yeet process cannot safely solve the
opposite direction. Yeet intentionally runs `asInvoker`; no elevated helper or
`ChangeWindowMessageFilterEx` workaround is used. Match the privilege level of
the source and destination instead.

## SmartScreen and signing

Development artifacts are unsigned and can trigger SmartScreen reputation
warnings. A stable public release should use an Authenticode certificate to
sign the executable and installer. See the
[Windows release guide](windows-release.md) for the optional CI signing flow.
