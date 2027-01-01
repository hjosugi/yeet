# Yeet

[![CI](https://github.com/hjosugi/yeet/actions/workflows/ci.yml/badge.svg)](https://github.com/hjosugi/yeet/actions/workflows/ci.yml)

Yeet holds files, folders and snippets while you switch windows on Wayland or
Windows. Drop them onto the shelf, release the mouse, then open the destination
and drag them out. Cancelling a drag leaves your items on the shelf.

![Yeet shelf holding two files](docs/screenshots/yeet-linux-dark.png)

To check which revision you have, select a file and press **Space**.
Use **←** and **→** to compare pictures in shelf order.
If two files share a name, their folders distinguish them. The other
row keeps its folder label after you send one, until you remove it or quit.
In the preview, **Ctrl+C** copies just that item, even if several rows
are selected on the shelf. Paste into a folder to copy the file, or into
a text editor to insert its path.
For a picture captured from the web, **Ctrl+C** copies the image.
Select a passage with the mouse or **Shift+Arrow** to copy only that text.
For long documents the preview shows the first 256 KiB. Clear the selection
to copy the original file or the full saved snippet.
Press **Esc** to return to the displayed row. You can preview WebP on
Windows and Linux, including the Nix and AppImage builds.

With the shelf in focus, press **Ctrl+V** to add what you copied.
To paste into a message, select only text and links on the shelf and
press **Ctrl+C**. Yeet copies the selected rows from top to bottom,
one per line. Selecting a file as well copies the group as files.
Drag a selected row to send just the selection. The handle at the top
sends the entire shelf.

On GNOME you can drag text and links back into Firefox even with the
Shell extension off. When Firefox provides a link title, the shelf shows it
alongside the address. Copying the link gives you its original URL.
To send just one passage, select it in the preview
and drag it into the message. The whole note stays on the shelf.
If a text box refuses an image, reopen the shelf and try another destination.

Yeet keeps pictures dragged from Firefox on Wayland as PNG files.
If Firefox includes a source link, its site appears below the filename.
Pasting the same picture without that link creates a separate item.
Drag a picture into a draft to attach it. To paste its source into the
message, right-click the picture and choose **Copy source link** before
dragging. Some mail apps read attachments only when saving or sending.
Pin the picture first if you might quit Yeet or resume tomorrow.

On Linux, drags out of the shelf copy by default. Hold Shift as you start
dragging to allow a move. On Windows, Explorer moves a file dropped on the
same drive. Hold Ctrl to copy. A selection with any pinned item always copies.

**Keep the originals.** The shelf points to your files and folders, even
when pinned. While running, Yeet follows renames and moves it can identify.
If you trash a file, its row leaves the shelf. Only the other rows you
selected stay selected. Put the original back within five minutes and
press **Ctrl+Z** on the shelf to restore the row and its pin.
Text and images dropped as snippets have their own stored content.

Removed something by mistake, or cancelled a conflict dialog in Files?
Click **Undo** on the shelf. If it hid, click the screen edge or run `yeet --toggle` and
press **Ctrl+Z** within five minutes. Keep Yeet running until then. If you
used Shift to move the original, undo that move in the destination app first.
With duplicate prevention on, re-adding the same original before pressing
**Ctrl+Z** restores its pin on the new row.

With two or more items and at least one pin, **Next pin** takes you to the
next pinned item. **Selected** counts the highlighted rows. **Clear unpinned**
shows how many items it will remove across the entire shelf.
**Tab** moves through row controls while keeping your selection.
Press **Ctrl+Tab** to leave the list without visiting every row.
If another app still has focus after a drop, click a row before pressing
**Space** to preview it. **Delete** removes the selected rows from the shelf.

Turning off **Restore shelf at launch** starts a temporary shelf next time.
Yeet keeps your saved shelf intact. Turn the setting back on before
quitting to combine the two shelves. With **Ignore duplicate items** on,
identical notes and matching pictures from the same source keep the saved
row and any pin from either shelf. If you leave restore off, temporary
items expire on quit, including pins.

On GNOME, [update the optional Shell extension](docs/gnome.md#the-gnome-shell-extension)
as well as the app to keep the shelf above other windows at the screen edge.
Try the [quick GNOME checks](docs/gnome.md#quick-checks) or see the
[compositor test matrix](docs/compositors.md) for the scope of testing.

## Quick start

On NixOS or another system with flakes enabled:

```sh
nix run github:hjosugi/yeet -- --hidden
```

On other Linux distributions, install GTK 4 and `gtk4-layer-shell`, then use
the [Linux release archive](#install-on-linux) or [build from source](#build-from-source).
Use `yeet --toggle` if the compositor does not support an edge strip.

On Windows, install with [Scoop](https://scoop.sh) —
`scoop bucket add yeet https://github.com/hjosugi/yeet` then `scoop install yeet`
— or download the setup EXE or portable ZIP from
[Releases](https://github.com/hjosugi/yeet/releases). Start Yeet, then press
Ctrl+Alt+Y (the configurable default) or left-click the notification-area icon.
Pressing the same shortcut twice quickly captures the clipboard. Development
and unsigned release artifacts can trigger SmartScreen; see the
[Windows notes](docs/windows.md).

## Why

[Yoink](https://eternalstorms.at/yoink/mac/) solves this beautifully on
macOS, but nothing does it *natively and well* on Wayland. Existing
options are either X11-era, CLI-only ([dragon](https://github.com/mwh/dragon)),
or Electron-based ([DropPoint](https://github.com/GameGodS3/DropPoint)) with
weak Wayland integration. Yeet is a native Rust/GTK 4 app designed for
Wayland first, with Windows kept in the same codebase.

## Comparison

<!-- markdownlint-disable MD013 -->

| Capability | Yeet | Yoink (macOS) | DropPoint | dragon |
| --- | --- | --- | --- | --- |
| Reveal as soon as a drag starts | Yes on X11/XWayland and Windows, on by default | Yes | Manual/shortcut | No |
| Reveal while dragging at a screen edge | Yes, via an always-mapped strip | Yes | Manual/shortcut | CLI launch |
| Native Wayland integration | `gtk4-layer-shell` with a documented fallback | N/A | Chromium/Wayland | GTK 3, X11-first |
| Windows support | Native backend in the same Rust codebase | No | Yes, Electron | No |
| Multi-item drag-out | Yes | Yes | Yes | Yes |
| Text/image snippets | Yes, preserving the stored MIME type | Yes | No | No |
| Hide automatically when empty | Yes | Yes | No | Optional exit mode |

<!-- markdownlint-enable MD013 -->

This table describes product shape, not compositor certification or a
performance benchmark. See the linked verification matrices for tested
environments.

## Core behavior

1. **Summon** — start dragging anything, anywhere, and the shelf comes out to
   meet you. Where the desktop cannot report that a drag began, a few-pixel
   *edge strip* at the edge of the screen catches the drag instead: drag files
   against it and the shelf slides out. Also summonable via global shortcut
   (Ctrl+Alt+Y by default) or `yeet <files…>` from a terminal.
2. **Hold** — drop any number of files (or text/image snippets) onto the
   shelf. Your mouse is free; go find the destination window/workspace.
3. **Release** — drag items (individually, multi-selected, or as a whole
   stack) out of the shelf into any app.
4. **Vanish** — when the last item leaves, the shelf shows **Undo** for
   five seconds before hiding. Hover over the restore button for five
   extra seconds. An unused shelf that appeared for a drag hides when the drag ends.

### Show while dragging

*Show while dragging* is on by default and is the setting that makes the shelf
behave like Yoink's: it appears the moment a drag starts, rather than when the
drag reaches the screen edge. The two triggers coexist — turning the mode off
in settings leaves the edge strip, the shortcut and the CLI exactly as they
were.

What the mode can be told depends on the session, and the settings switch says
which one you have:

<!-- markdownlint-disable MD013 -->

| Session | Drags that summon the shelf |
| --- | --- |
| X11, or Wayland with XWayland running | Every X11 and XWayland drag source, via the XFIXES notification that XDND's own selection changed hands |
| Windows | Any application that draws a drag image, which is what Explorer, browsers and Office all do |
| Wayland with no XWayland | None: a Wayland client is not allowed to see drags outside its own surfaces, so the edge strip stays the trigger |

<!-- markdownlint-enable MD013 -->

Yeet learns only *that* a drag exists. Nothing about its contents is read
unless it is dropped on the shelf.

## Running in the background

The tray, shortcuts and drop targets wait for events. An empty, hidden
shelf has no polling loop. Undo lasts five minutes. Yeet then deletes
removed snippets, except files handed to another app by drag and drop.
Those stay readable for up to 24 hours after the last handoff. Quitting
Yeet ends both periods and cleans up removed snippets.

Drags that reach the strip are detected by the strip itself, which is an
ordinary drop target declared for files, URI lists, text and images. A drag
that carries none of those is not offered to it, and a pointer crossing the
strip without a drag in progress does nothing at all.

*Show while dragging* adds one subscription, and it is a subscription rather
than a hook: on X11 it is `XFixesSelectSelectionInput` on `XdndSelection`, the
selection XDND requires a drag source to own, and on Windows it is an
out-of-context `SetWinEventHook` that reports top-level windows being created
— nothing of Yeet is loaded into the applications being watched. Neither one
reads the drag's contents, and neither can see a drag that does not exist.

The end of a drag is the one thing no such notification reports, so while a
drag Yeet has already reacted to is still in flight, X11 sessions ask the
server every 0.12 seconds whether a pointer button is still held. That
sampling starts with the drag and stops with it; between drags there is
nothing to sample and no timer to run.

When you press the shelf's grip, Yeet checks for release every 0.12 seconds
because the window manager can consume the release event. It saves a new
position only if you moved the shelf and let go. The check stops on release
or when you hide the shelf. With the grip focused, each arrow key moves
the shelf and saves the new position without starting a drag.

## Platform integration

<!-- markdownlint-disable MD013 -->

| | Wayland (Linux) | Windows |
| --- | --- | --- |
| Summon on drag | XFIXES `XdndSelection` owner notification (X11/XWayland) | `SetWinEventHook`, out of context |
| Edge trigger | `zwlr_layer_shell_v1` via `gtk4-layer-shell` | topmost frameless OLE drop-target strip |
| Shelf window | layer-shell overlay surface | frameless topmost tool window |
| Global shortcut | XDG GlobalShortcuts portal, with `yeet --toggle` fallback | configurable, default Ctrl+Alt+Y via `RegisterHotKey` |
| Drag in/out | `wl_data_device` (via GTK/GDK) | native OLE drag source and drop target |
| Tray | StatusNotifier menu | native notification-area menu |
| GNOME integration | Optional Shell extension or XWayland | — |

<!-- markdownlint-enable MD013 -->

## Current features

- Drop files, folders, URI lists, text and images. Local files are normalized,
  ordinary HTTP(S) links become shortcuts, and unsupported or
  unavailable URIs are reported instead of silently becoming broken items.
- Drag one item or a Ctrl-selected group back out. Cancelled drags stay on the
  shelf; accepted drops remove only unpinned items. Drags containing a pinned
  item are copy-only, so a move cannot invalidate a saved shelf entry.
- Drag a snippet or press Ctrl+C to use its text, URL or image in another
  app. To insert a link or text into a message body, use Ctrl+C and paste.
  On Linux, a group of text snippets or links travels as one selection
  with a line break between items. Files can save this as a single text
  document. A selection that includes a picture or file travels as
  separate files.
- Atomic shelf persistence and single-instance argument forwarding.
- `yeet FILE...`, `--toggle`, `--clear`, `--hidden` and `--help`.
- Show while dragging: the shelf reveals itself as soon as a drag starts
  anywhere, and steps back out of the way if the drag ends without using it.
  On by default, switchable in settings, and never a replacement for the edge
  strip, the shortcut or the CLI.
- A strip on every monitor; the shelf opens on the monitor the drag entered.
- `gtk4-layer-shell` overlay surfaces where available and a documented GNOME
  shortcut/CLI fallback.
- GTK theme following, a configurable Windows global shortcut (Ctrl+Alt+Y by
  default), and a Windows backend that reapplies `HWND_TOPMOST` whenever the
  shelf is shown. A failed shortcut change reports the conflict and restores
  the previous registration when possible.
- Clipboard capture, image/text preview, context actions, persistent settings,
  configurable edge width, shelf opacity and per-user autostart.
- On X11, XWayland and Windows, drag the grip, or Tab to it and use the
  arrow keys. The shortcut and `yeet --toggle` open the shelf where you
  left it. On a smaller display the shelf
  stays in view and remembers your original position. A drag or a click
  on the screen edge opens it at the chosen edge for that visit. Changing
  the edge in Settings clears the saved position.
- Full keyboard navigation and GTK accessibility metadata, English/Japanese UI,
  reduced-motion support, and Linux StatusNotifier plus native Windows tray
  menus.
- The Windows notification-area icon shows the shelf item count, toggles the
  shelf on left-click, and offers Show/Hide, Capture Clipboard, Clear, Settings,
  and Quit actions.

Windows-target compilation covers these native paths, but the tray interactions,
shortcut conflict/rollback behavior, and topmost behavior across real Windows
focus/display changes still require the checks in
[Windows behavior and verification](docs/windows.md).

## Install on Windows

### Scoop (recommended)

[Scoop](https://scoop.sh) installs the portable build and keeps it up to date.
The manifest lives in this repository's [`bucket/`](bucket) directory, so add the
repo as a bucket and install:

```powershell
scoop bucket add yeet https://github.com/hjosugi/yeet
scoop install yeet
```

Later, update to the newest release with:

```powershell
scoop update yeet
```

Scoop installs into your user profile (no administrator rights required) and
`scoop uninstall yeet` removes it cleanly. Your settings in
`%APPDATA%\hjosugi\Yeet` are preserved across updates and uninstalls. If another
bucket also provides a `yeet`, disambiguate with `scoop install yeet/yeet`.

### Installer or portable ZIP

Alternatively, download the setup EXE or portable ZIP from
[Releases](https://github.com/hjosugi/yeet/releases). With an empty shelf Yeet
stays in the background — a notification-area icon plus a thin screen-edge strip
— and does not open a window until you summon it with Ctrl+Alt+Y, a tray click,
or a drag against the edge. See the [Windows notes](docs/windows.md) for
SmartScreen and runtime details.

## Install on Linux

### AppImage (no dependencies)

The AppImage carries its own GTK 4 runtime, so it runs on any distribution
without installing anything else:

```sh
curl -fLO https://github.com/hjosugi/yeet/releases/latest/download/yeet-0.7.14-linux-x86_64.AppImage
chmod +x yeet-0.7.14-linux-x86_64.AppImage
./yeet-0.7.14-linux-x86_64.AppImage --hidden
```

### yeetup (installs, updates and removes)

`yeetup` downloads the release for your platform, verifies it against the
published checksums, installs it and records what it wrote:

```sh
curl -fLO https://github.com/hjosugi/yeet/releases/latest/download/yeetup-0.7.14-linux-x86_64
chmod +x yeetup-0.7.14-linux-x86_64
./yeetup-0.7.14-linux-x86_64 install      # into ~/.local, no sudo
```

Later, `yeetup update` moves to the newest release, `yeetup status` reports what
is installed, and `yeetup uninstall` removes exactly the files it added. Use
`--system` to install into `/usr/local` instead, or `--prefix DIR` for any other
location. The same binary is published for Windows and macOS, though the macOS
build is a plain GTK application: it has no platform backend yet, so it has no
always-on-top shelf, no tray icon and no global shortcut.

### Release archive

Download the current release archive and install it under `/usr/local`:

```sh
version=0.7.14
base="https://github.com/hjosugi/yeet/releases/download/v${version}"
curl -fLO "$base/yeet-${version}-linux-x86_64.tar.gz"
curl -fLO "$base/SHA256SUMS-linux.txt"
grep "yeet-${version}-linux-x86_64.tar.gz" SHA256SUMS-linux.txt | sha256sum -c -
tar -xzf "yeet-${version}-linux-x86_64.tar.gz"
root="yeet-${version}-linux-x86_64"
sudo install -Dm755 "$root/bin/yeet" /usr/local/bin/yeet
(cd "$root/share" && find . -type f \
  -exec sudo install -Dm644 '{}' "/usr/local/share/{}" \;)
yeet --hidden
```

Each file is installed individually rather than with `cp -a` on the whole
`share` directory. Distributions such as Arch ship `/usr/local/share/man` as a
symlink into `/usr/share/man`, and a recursive copy tries to replace that
symlink with a directory instead of writing through it.

Install the GTK runtime first:

```sh
# Arch Linux
sudo pacman -S gtk4 gtk4-layer-shell

# Fedora
sudo dnf install gtk4 gtk4-layer-shell

# Ubuntu 25.10 or newer
sudo apt install libgtk-4-1 libgtk4-layer-shell0
```

Ubuntu 24.04 has GTK 4 but no `gtk4-layer-shell` package. Install the pinned
upstream library used by CI before running Yeet:

```sh
sudo apt update
sudo apt install libgtk-4-dev libwayland-dev wayland-protocols meson ninja-build
git clone --depth 1 --branch v1.3.0 \
  https://github.com/wmww/gtk4-layer-shell.git /tmp/gtk4-layer-shell
meson setup /tmp/gtk4-layer-shell/build /tmp/gtk4-layer-shell \
  --prefix=/usr/local -Dexamples=false -Ddocs=false -Dtests=false \
  -Dintrospection=false -Dvapi=false
ninja -C /tmp/gtk4-layer-shell/build
sudo ninja -C /tmp/gtk4-layer-shell/build install
sudo ldconfig
```

The release archive currently targets x86-64. Arch users can alternatively
build `packaging/arch/PKGBUILD`; Nix users can run
`nix run github:hjosugi/yeet`.

## Build from source

Requires Rust ≥ 1.92, GTK ≥ 4.10 and, on Wayland,
`gtk4-layer-shell`. Install the development packages provided by your
distribution. Ubuntu 24.04 does not package the GTK4 version of layer-shell;
the CI workflow shows the pinned upstream source-build commands used there.

```sh
cargo build --release
cargo test
./target/release/yeet --hidden
```

At runtime Yeet checks whether layer-shell is supported. If it is unavailable,
the shelf uses a regular window and no edge strip is created. Bind
`yeet --toggle` in the compositor configuration for that fallback. Windows
builds use the UCRT64 GTK package in MSYS2; CI contains the exact setup.

PDF previews use `pdftoppm` when Poppler is installed and otherwise open in
the system's default PDF application.

See [Wayland compositor verification](docs/compositors.md),
[Yeet on GNOME](docs/gnome.md) and
[Windows behavior and limitations](docs/windows.md) before filing a
platform-specific bug. Contributors updating README media should follow the
[reproducible demo-capture contract](docs/demo-capture.md); missing captures are
tracked there and must not be replaced with mockups.

## Troubleshooting

**Console windows flash open and shut when Yeet starts (Windows).** In v0.6.0
and earlier, Yeet read the Windows light/dark setting by running `reg.exe`, and
did so on every realize and map of the shelf and of every edge strip. From the
GUI subsystem each of those spawns gets its own console window, so a launch
flashed roughly ten of them and paid for a process spawn each time. The theme
read and the autostart entry now use the registry API directly: nothing is
spawned, and no console appears. PDF previews, which do still run `pdftoppm`,
create it with `CREATE_NO_WINDOW`.

**A launch that leaves nothing on screen.** Start-up failures are appended to a
log file, because a GUI-subsystem process has no console to print them to:

<!-- markdownlint-disable MD013 -->

| Platform | Log |
| --- | --- |
| Windows | `%LOCALAPPDATA%\hjosugi\Yeet\data\yeet.log` |
| Linux | `$XDG_DATA_HOME/yeet/yeet.log`, usually `~/.local/share/yeet/yeet.log` |
| macOS | `~/Library/Application Support/io.hjosugi.Yeet/yeet.log` |

<!-- markdownlint-enable MD013 -->

`yeet --help` prints the path for the machine it runs on. Rust panics and GTK's
own warnings both land there, so a session that cannot open a display records
that instead of losing it with the console. A launch that leaves *nothing* in
the log never reached Yeet's own code at all: on Windows that means the GTK
runtime could not be loaded, so install with the setup EXE or Scoop rather than
copying `yeet.exe` out of the portable ZIP on its own.

**Diagnostics.** `YEET_BACKEND` forces the Linux shelf backend
(`layer-shell`, `x11`, `extension` or `plain`) when the automatic choice is
wrong, and `YEET_DEBUG` traces the desktop-portal exchange behind the global
shortcut on stderr. Both are listed by `yeet --help`.

## Prior art & credits

- [Yoink for Mac](https://eternalstorms.at/yoink/mac/) by Eternal Storms
  Software — the original UX this project chases.
- [DropPoint](https://github.com/GameGodS3/DropPoint) — cross-platform
  Electron shelf; reference for tray/shortcut UX and drag-out handling.
- [dragon](https://github.com/mwh/dragon) — drag-and-drop source/sink
  for the terminal.

## License

MIT — see [LICENSE](LICENSE).
