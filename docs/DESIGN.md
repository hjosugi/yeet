# Yeet — Design Document

A native drag-and-drop shelf ("Yoink alternative") that works *perfectly* on
Wayland and Windows.

## 1. Goals

- **G1 — Drag-summoned shelf.** While the user is dragging files, the shelf
  becomes reachable at a screen edge; dropping files parks them there.
- **G2 — Vanish when empty.** When the last item is dragged out (or removed),
  the shelf hides itself. This is the defining behavior of the app.
- **G3 — Wayland-native.** First-class behavior on wlroots compositors
  (sway, Hyprland, river, niri) and KWin, without X11/XWayland hacks.
- **G4 — Windows-native.** The same UX on Windows 10/11, not a port
  afterthought: correct DPI, dark mode, tray, hotkey, Explorer drag semantics.
- **G5 — Predictable drag semantics.** Linux drags keep the original unless
  the user explicitly allows a move. Windows retains Explorer's defaults.
- **G6 — Lightweight.** Native toolkit, no bundled browser runtime, near-zero
  idle cost.

### Non-goals (v1)

- macOS support (Yoink already exists there).
- Full clipboard *manager* (Yeet captures the current clipboard on demand but
  does not keep clipboard history; competing with CopyQ is not the point).
- Cloud sync / Handoff-style device transfer.

## 2. Prior art

| | Yoink (macOS) | DropPoint (Electron) | dragon (GTK3 CLI) | **Yeet** |
|---|---|---|---|---|
| Summon on drag | ✅ global drag detection | ❌ manual/shortcut | ❌ CLI | ✅ drag watch where the session reports drags, edge strip everywhere (see §5) |
| Hide when empty | ✅ | ❌ | option (`--and-exit`) | ✅ core requirement |
| Wayland | — | ⚠️ weak (Chromium) | ⚠️ X11-first | ✅ layer-shell |
| Windows | — | ✅ | ❌ | ✅ |
| Stack / multi-drag | ✅ | ✅ | ✅ | ✅ |
| Non-file snippets | ✅ | ❌ | ❌ | ✅ (text/images) |
| Runtime | native | Electron | GTK3 | Rust + GTK 4 |

Yoink's shelf UI (reference: real-world usage screenshots) is a narrow
vertical panel at the screen edge: thumbnail + filename per item, per-item
hover controls (remove ✕, QuickLook preview 👁, pin/unlock 🔒), and a footer
with a settings gear and a clear-all button. Yeet adopts this layout.

## 3. Architecture

**Stack: Rust (≥ 1.92) / gtk4-rs / gtk4-layer-shell, Cargo.**

Why this stack:

- **Python + PySide6** — excellent cross-platform DnD, but no safe Python API
  for assigning a Qt client surface the layer-shell role. Rejected by G3.
- **Go + Fyne** — simple distribution, but external drag-source and
  layer-shell support do not cover the core workflow. Rejected by G1/G3.
- **Electron (DropPoint's stack)** — proven drag-out via
  `webContents.startDrag()`, but no layer-shell, flaky Wayland global
  shortcuts, and a heavy runtime. Rejected by G3/G6.
- **Rust + GTK 4** — GTK/GDK maps drag-and-drop to `wl_data_device` on Wayland
  and OLE on Windows. Safe Rust bindings cover both GTK and layer-shell, so
  application and platform integration code share one implementation language.
  Chosen.

### Module layout

```
src/
  main.rs      GtkApplication lifecycle and forwarded CLI arguments
  model.rs     ShelfItem, persistence, dedupe and pin/removal rules
  ui.rs        GTK shelf and strip lifecycle, selection and settings
  ui/rows.rs   item labels, thumbnails and context actions
  ui/drag_source.rs   outgoing drag selection, actions and providers
  ui/drop_target.rs   incoming data negotiation and import
  ui/preview.rs       previews and temporary PDF rendering
  ui/removal.rs       recoverable shelf removals and snippet cleanup
  platform/    layer-shell, GNOME, X11 and native Windows integration
  settings.rs  persisted user preferences
```

Platform functions expose one small surface configuration boundary:

```text
configure_shelf(window)
configure_edge(window, monitor, strip_size)
set_shelf_monitor(window, monitor)
```

Selection at startup: Wayland + layer-shell protocol available → `wayland`;
Windows → `windows`; otherwise → `fallback`. GNOME prefers the companion
extension, then XWayland. Other Wayland desktops are checked for protocol
availability at runtime.

## 4. Core UX specification

### Shelf lifecycle

```
hidden ──(drag begins anywhere / drag hovers edge strip
          / hotkey / CLI / tray)──────────────────────▶ visible
visible ──(last item leaves shelf)──▶ hidden          [G2]
visible ──(Esc / focus loss with 0 items)──▶ hidden
visible ──(the drag that summoned it ended, nothing dropped)──▶ hidden
visible + pinned items ──▶ stays visible until unpinned & empty
```

A shelf that appeared for a drag is put back when that drag ends unused, and
that is deliberately not the same rule as "hide when empty": the user never
asked for this shelf, so it leaves without consulting the setting that governs
the ones they did ask for. A shelf that was already visible is never taken
away by a drag ending.

### Items

- An item is a **URL list entry**: local file/dir URL, or a *snippet*
  (text/image dropped from an app) materialized as a temp file.
- By default an existing path, web URL or identical text selection is
  highlighted when added again. Two pictures are duplicates only if both
  the saved PNG bytes and the source address match.
- Rows show an icon or thumbnail and a two-line name. Long names keep
  their ends so that revision labels and extensions are still visible.
  Matching file names also show the parent folder.
- The footer shows the item count, selection size and shelf-wide controls.
  The restore button appears while a removal is recoverable.

### Drag in

- Accept `text/uri-list` (files from any file manager / browser downloads),
  plain text, and images. Multi-file drops create one item per file.
- For a text-only Wayland offer with alternate UTF-8 spellings, request
  each advertised format in turn and finish the drop once. Firefox can
  return an empty stream for the first spelling. Leave file lists, images
  and typed string offers to GTK when no fallback is needed.
- Firefox can offer both a web address and the pixels of a picture.
  When a drop contains `text/x-moz-url` and an image format, prefer PNG,
  then try the other offered image formats. A real local file list or
  multiple links take precedence over a preview. Never fetch the URL.
  Keep the address for attribution. Only a shortcut uses it as its payload.

### Drag out

- Single item, multi-selection (Ctrl/Shift-click), or **stack mode**
  (grab the stack header to drag all items together).
- Linux offers `Copy` by default. Files can otherwise choose to move the
  original based on what it has cached about the source directory. Starting
  with Shift held offers `Copy | Move`, leaving the final choice to the target.
  Windows offers both actions by default. A drag with any pinned item only
  offers `Copy` on every platform. Choose the action before excluding
  missing originals, so losing a pin mid-gesture cannot enable a move.
- A cancelled drag keeps all entries. A recipient can acknowledge a drop
  before opening the files, or cancel a conflict dialog later. Detach
  unpinned entries as one batch on acceptance. A mail client may read the
  file only when sending. Keep managed files readable for up to 24 hours
  after the last accepted drag or until normal shutdown. Only clean up
  files after both that hold and the five-minute undo period have ended.
  Ctrl+Z restores entries at their original positions while those
  paths exist. It never reverses file operations. Missing paths stay in
  the same undo entry until expiry, so undoing a move in Files allows a retry.
- A group containing only text snippets or web links offers one joined
  text selection on Linux. Adding several file URIs to that offer makes
  Firefox repeat the entire selection for every URI. File and mixed
  groups still use the file list.
- On Wayland, GDK can advertise a typed clipboard file list as plain text
  containing local paths. When the selection includes managed snippets
  and requires a file transfer, offer explicit file URIs to file managers.
  Copying a single picture or a group of text and links still copies the content.
- The same recovery window applies to removing rows and clearing unpinned
  items. After removal or a handoff the empty shelf shows Undo for five
  seconds. Hovering over Restore adds another five seconds, and a press
  can finish even if the timeout elapses. The recipient keeps focus for
  any conflict prompt. CLI clear
  still takes effect immediately.

## 5. Platform strategy

### 5.1 The core problem: detecting a drag globally

macOS lets Yoink observe global drags. **Wayland forbids this by design**
(clients only see drags that enter their own surfaces), and Windows exposes no
drag hook by that name. The portable answer is the floor, and two of the three
sessions can do better than it:

> Keep a **tiny always-present edge strip** (4–8 px) owned by Yeet at a
> screen edge. During any DnD, the moment the user drags onto the strip the
> compositor/OS delivers `drag-enter` to us — we then reveal the shelf right
> next to it, and the user drops onto the shelf. The strip *is* the global
> drag detector, implemented with only public APIs on both platforms.

**Summon on drag** (`summon_on_drag`, default on) adds the trigger Yoink
actually has, wherever the session can supply it. It never replaces the strip:
where the notification is unavailable the setting simply has nothing to act on,
and the strip, the shortcut and the CLI are untouched everywhere.

- **X11 and XWayland.** XDND obliges a drag source to own the `XdndSelection`
  selection for the duration of the drag, so `XFixesSelectSelectionInput` on
  that selection turns drag-start into an ordinary X event. This covers a pure
  X11 session completely, and a Wayland session partially: XWayland clients are
  always seen, Wayland-native ones only where the compositor mirrors its own
  drags into `XdndSelection`, as Mutter does.
- **Windows.** An out-of-context `SetWinEventHook` over
  `EVENT_OBJECT_CREATE`/`EVENT_OBJECT_DESTROY` watches for the `SysDragImage`
  window the shell drag helper creates and destroys around a drag. Nothing is
  injected into the observed process, and `WINEVENT_SKIPOWNPROCESS` keeps
  Yeet's own drag-out from looking like a reason to appear.
- **Native Wayland with no XWayland.** Unavailable, and correctly so. The
  settings switch is disabled and says the edge strip is the trigger.

Neither backend reads what is being dragged; both report only that a drag
exists. Drag *end* is reported by neither — XDND keeps the selection past the
drop so the target can still fetch the data — so it is sampled instead, and
only between a drag Yeet has already reacted to and its end. For an X11 drag
source the sample is the pointer button. A Wayland-native drag that Mutter
mirrors gives XWayland nothing to sample: neither its button nor any pointer
motion reaches X while it lasts. Mutter does answer `TARGETS` on
`XdndSelection` for exactly as long as it holds the drag, from its own
bookkeeping and without involving the drag source, so a refused `TARGETS`
request marks the end. The type list in a granted answer is discarded unread.

### 5.2 Wayland (Linux)

- **Edge strip:** `zwlr_layer_shell_v1` surface via **gtk4-layer-shell**,
  layer=`overlay`, anchored to one edge,
  `exclusive_zone=0` so it overlays without reserving space. Works on
  wlroots compositors and KWin.
- **Shelf:** a *second* layer surface anchored adjacent to the strip.
  Two surfaces (rather than resizing one mid-drag) so the active drag simply
  crosses from strip → shelf; surface-resize-during-drag is compositor
  minefield territory. **[Spike S1: validate on sway/Hyprland/KWin.]**
- **Summon on drag:** XFIXES on `XdndSelection` over a private X connection,
  covering XWayland drag sources on a Wayland session and every source on an
  X11 one. See §5.1.
- **Global shortcut:** `org.freedesktop.portal.GlobalShortcuts` registers the
  toggle binding on Wayland. If the portal or backend is unavailable, a
  compositor keybinding invokes `yeet --toggle` over the single-instance IPC.
- **GNOME:** The [Shell extension](gnome.md) identifies new Wayland windows
  when shown, raises the shelf and positions it beside the edge strip.
  Without it Yeet uses XWayland where available.
- **Clipboard capture:** on-demand through GDK, from the footer button (and a
  double hotkey press on Windows); Yeet does not watch clipboard history.
- **HiDPI:** GTK/GDK negotiates output scaling; verify fractional scaling per
  compositor.

### 5.3 Windows

- **Edge strip:** frameless `WS_EX_TOPMOST | WS_EX_TOOLWINDOW` window,
  4–8 px at the edge, registered as an OLE drop target through GDK's normal
  `DropTarget`. Same reveal flow as Wayland.
- **Shelf:** frameless topmost tool window, edge-snapped, rounded corners +
  dark mode via DWM attributes. `WS_EX_TOPMOST` and `HWND_TOPMOST` are
  reapplied whenever the shelf is mapped.
- **Summon on drag:** out-of-context `SetWinEventHook` watching for the
  `SysDragImage` window. See §5.1.
- **Hotkey:** Ctrl+Alt+Y via `RegisterHotKey`; a quick double press captures
  the clipboard.
- **Tray:** a native notification-area menu exposes show/hide, clipboard
  capture, clear, settings and quit; Linux uses StatusNotifierItem.
- **DPI:** per-monitor v2 manifest; multi-monitor strip placement.
- **Drag out:** GDK → OLE; verify copy/move against Explorer,
  browsers, Office. **[Spike S2: drags from/to elevated apps are blocked by
  UIPI — document, don't fight.]**
- **Autostart:** `HKCU\...\Run` key (Windows) / XDG autostart `.desktop`
  (Linux), off by default.

### 5.4 Single instance & CLI

`GtkApplication`/`GApplication` owns the application id; later invocations
forward their command line to the primary instance.
`yeet FILE… | --toggle | --clear` — dragon-style terminal integration.

## 6. Data & persistence

- Model: the Rust `ShelfModel` is the single source of truth; UI mutations
  refresh the list and hide the shelf when it becomes empty.
- Files and folders remain references. While Yeet runs, GIO monitors shared
  by files with common ancestors report moves and removals. On Linux an `O_PATH` handle
  can identify a local move when the destination directory is unwatched.
  Keep that handle across a successful rename and recheck the file after
  installing the new watch. This covers a second move during the save.
  Coalescing events keeps a save by atomic replacement at the original path.
  If the path disappears and the destination is unknown or in the trash,
  the reference can be restored for five minutes after the user puts the
  original back. Filesystems without change notifications and moves made
  while Yeet is closed may require adding the file again. Managed snippets
  stay outside this tracking.
- Persistence: atomically replaced JSON in the platform project data directory
  (`~/.local/share` semantics on Linux, `%LOCALAPPDATA%` on Windows).
  With restore disabled, the next launch uses a temporary shelf and leaves
  saved items intact. Enabling restore merges both shelves immediately.
  If saving fails, the temporary items remain available for another attempt.
  On normal quit, Yeet removes temporary snippets and preserves saved ones.
  Pinning a temporary item does not extend its lifetime past quit.
- Settings: atomically serialized Rust settings plus a GTK dialog. Keys:
  screen edge, strip size, disabled outputs, autostart, theme, language,
  reduced motion, restore-on-launch and auto-hide (default **on**).

## 7. Packaging

| Target | Artifact |
|---|---|
| Arch | AUR-ready `yeet-shelf` and `yeet-shelf-git` PKGBUILDs in-repo |
| Any Linux | Flatpak `io.github.hjosugi.Yeet` (Flathub); note: layer-shell OK in Flatpak |
| Nix | in-repo derivation |
| Windows | Inno Setup installer + portable zip + Scoop bucket; `yeetup` for install/update |
| CI | GitHub Actions: Linux + Windows build on PR; artifacts on tag |

Binary name `yeet`; the Arch package name is `yeet-shelf` to avoid
collisions with unrelated tools.

## 8. Testing

- **Unit:** ShelfModel, persistence and path handling (`cargo test`).
- **Wayland integration (CI):** a headless Weston session proves the native
  Wayland backend launches and remains responsive. Real DnD stays in the
  compositor matrix because synthetic input is compositor-specific.
- **Windows:** CI build + launch smoke test; manual test plan for DnD
  against Explorer/browsers.
- **Manual matrix:** sway, Hyprland, KWin (X11-free), GNOME (fallback),
  niri × single/multi-monitor × fractional scaling; Windows 10 + 11.

## 9. Risks & spikes

| ID | Risk | Mitigation |
|---|---|---|
| S1 | Mid-drag reveal: does the drag cleanly continue from strip surface onto the shelf on every compositor? | Two-surface design with a pre-mapped transparent shelf and an empty input region while hidden; verify per compositor |
| S2 | Windows UIPI blocks DnD with elevated apps | Document; optional elevated helper is out of scope |
| S3 | GDK drag completion/cancellation differences across compositors | Check the selected action at drag end; cover with the compositor matrix |
| S4 | GNOME has no layer-shell for third parties | Fallback mode is a first-class citizen, not an afterthought |
| S5 | GlobalShortcuts portal absent on some compositors | Always ship `yeet --toggle` IPC path for native keybinds |

## 10. Milestones

- **M0 Foundation** — scaffold, CI (Linux+Windows), single-instance, identity.
- **M1 Core shelf** — model, shelf UI, drop-in, drag-out, auto-hide-on-empty,
  multi-select, stack, pin, context menu, persistence, snippets, CLI.
- **M2 Wayland** — layer-shell strip + shelf, S1 spike, multi-monitor,
  portal shortcuts, GNOME fallback, compositor matrix.
- **M3 Windows** — strip, shelf chrome, hotkey, tray, DPI, Explorer
  semantics, autostart, S2 spike.
- **M4 Settings & polish** — settings UI, theming, i18n (en/ja), animations,
  accessibility, clipboard capture.
- **M5 Packaging & release** — Flatpak/AUR/Nix/AppImage/Inno/Scoop, `xtask`
  packaging and the `yeetup` installer, release CI,
  demo media, v1.0 checklist.

The complete work breakdown lives in the GitHub issues, one issue per task,
labeled by area and milestone.
