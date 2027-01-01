# Wayland compositor compatibility

This document separates implemented behavior from behavior that has been
confirmed on real compositor versions. Do not mark a row green from a nested
Wayland session or a compile-only CI run.

## Expected modes

| Environment | Mode | Edge drag summon | Summon on drag | Other summon path |
|---|---|---:|---|---|
| sway / Hyprland / niri / river | `gtk4-layer-shell` overlay | expected | XWayland sources only, and only when XWayland is running | `yeet --toggle` |
| KDE Plasma (Wayland) | `gtk4-layer-shell` overlay | expected | XWayland sources only, and only when XWayland is running | compositor binding |
| GNOME Shell | XWayland dock strips + `_NET_WM_STATE_ABOVE` shelf | expected | every drag source | portal shortcut, `yeet --toggle` |
| GNOME Shell + Yeet extension | native Wayland, raised and placed by the extension | expected | every drag source, while XWayland is enabled | portal shortcut, `yeet --toggle` |
| X11 session | dock strips + `_NET_WM_STATE_ABOVE` shelf | expected | every drag source | `yeet --toggle` |

"Summon on drag" is the `summon_on_drag` setting, on by default. It subscribes
to XFIXES notifications for the `XdndSelection` selection, which every XDND
drag source must own while it drags. Mutter also takes that selection for
every Wayland-native drag, so that XWayland windows can accept the drop, which
makes native drags visible on GNOME too. Whether other compositors do the same
has not been checked, so their rows still read "XWayland sources only" and the
edge strip remains the trigger for native drags there. A session with no
`DISPLAY` at all disables the setting outright.

The end of a native drag cannot be read from XWayland's pointer: neither the
button nor any motion reaches X while the compositor holds the drag. Yeet asks
the selection owner for `TARGETS` instead, which Mutter grants for exactly as
long as the drag is alive.

Yeet checks `gtk4-layer-shell` protocol support at runtime. It configures
separate overlay surfaces for the always-mapped strip and shelf, with
`exclusive_zone=0`. The strip uses `KeyboardMode::None`; the shelf uses
`KeyboardMode::OnDemand`.

In layer-shell mode the shelf surface is mapped at startup, before any drag
begins. While hidden it is fully transparent and has an empty GDK input region,
so pointer and drag events pass through to the application below. Entering an
edge restores the existing shelf surface's full input region and reveals its
contents; it does not create or assign a new Wayland surface role during the
active drag. Normal-window fallback mode continues to unmap the hidden shelf.

GNOME is no longer a fallback-only environment. Mutter implements no
layer-shell protocol and gives Wayland clients no way to raise or place
themselves, so Yeet either runs through XWayland — where Mutter does honour
`_NET_WM_WINDOW_TYPE_DOCK` and `_NET_WM_STATE_ABOVE` — or, when the companion
GNOME Shell extension is enabled, stays a native Wayland client that the
extension raises and positions. See [Yeet on GNOME](gnome.md). The XWayland path
needs no setup but is upscaled by the compositor on fractionally scaled
monitors; the extension path is not.

The configured strip width is treated as a physical-pixel target. Yeet converts
it to a logical width using each monitor's GDK scale factor and rebuilds the
affected strips when monitor scale or geometry changes. GTK remains responsible
for fractional buffer scaling and rendering; the real-compositor matrix below
is still required before claiming a fractional or mixed-DPI configuration.

## Release verification matrix

Use native file-manager drags. Repeat every row at 100% and a fractional scale,
then repeat with two monitors whose scale factors differ.

| Check | sway | Hyprland | KWin | GNOME | niri | Cosmic |
|---|---:|---:|---:|---:|---:|---:|
| Strip appears on each output | ⬜ | ⬜ | ⬜ | 🟨 | ⬜ | ⬜ |
| Entering strip reveals shelf mid-drag | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ |
| XWayland drag reveals shelf without the strip | ⬜ | ⬜ | ⬜ | 🟨 | ⬜ | ⬜ |
| Unused summon-on-drag shelf hides when the drag ends | ⬜ | ⬜ | ⬜ | 🟨 | ⬜ | ⬜ |
| Drag continues strip → shelf and drops | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ |
| Shelf stays above the drag source | ⬜ | ⬜ | ⬜ | 🟨 | ⬜ | ⬜ |
| Shelf opens on entered output | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ |
| Drag-out accepted removes item | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ |
| Drag-out cancelled keeps item | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ |
| Ctrl/Shift target action is honored | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ |
| Global shortcut binds and fires | ⬜ | ⬜ | ⬜ | 🟨 | ⬜ | ⬜ |
| `yeet --toggle` reaches first instance | ⬜ | ⬜ | ⬜ | ✅ | ⬜ | ⬜ |
| Output hotplug recreates strips | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ |
| Mixed-scale windows stay sharp | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ | ⬜ |

⬜ untested ・ 🟨 partially verified ・ ✅ verified interactively

For **v0.7.11**, a GNOME Shell 51.2 session on Fedora 45 without the
extension reproduced a drop back into Firefox that inserted a local
snippet path. The corrected transfer delivered all 67 UTF-8 bytes once.
After a plain text box refused a picture, the shelf reopened from the
edge and the next text drop succeeded. With the extension, the shelf
kept its eight-pixel gap through text scaling and a hide/reopen cycle.
The Xvfb regression test also exercises a delayed read, a missing reply,
an explicit refusal and both Xdnd v4 and v5 success replies.

For **v0.7.10**, in an isolated GNOME Shell 51.2 session on Fedora 45,
Firefox 162.0.2 offered a linked image and its page address on Wayland.
An offline Thunderbird 162 draft received a 175×161 PNG matching all
28,175 source pixels, including when first saved 306 seconds after an
unpinned drop. Two pictures and an ordinary link from the same
page also survived a shelf restart. Pasting a mixed selection copied the
files into Files without inserting local paths in the mail body.

For **v0.7.8**, the packaged AppImage opened on two headless Sway outputs
with XWayland unavailable and kept an edge strip on each through scale
changes. In GNOME Shell 51.2, changing text size from 100% to 200% and
back moved the top of the active strip from 32 to 65 and back to 32
logical pixels on a 1500×960 virtual monitor. A Shift drag that lost a
pinned file while the mouse was down copied the two remaining files.
On the same GNOME setup, Zen 1.28b reproduced the empty drop with
Yeet 0.7.6. With the 0.7.8 AppImage, the selection reached the shelf
and returned to a Zen text field in one drop, preserving all 63 UTF-8
bytes. Firefox 162.0.2 also preserved the selection.

For **v0.7.7**, a separate headless GNOME Shell 51.2 session on Fedora 45
ran the extension and GTK clients on native Wayland with XWayland disabled.
On a single 3200×1800 virtual monitor at 166⅔%, dragging a folder in Files
to the edge revealed the shelf above the maximized window. Dropping it
on the shelf and dragging it back out copied the folder, Shift allowed a
move, and Esc left the original and the shelf item intact. A Firefox
selection containing Japanese, accented text and an emoji matched the
saved text byte for byte. The shelf kept its gap and keyboard focus
stayed with the active window through changes to 125%, 200% and back.
These virtual-display checks are separate from the physical monitor and
mixed-DPI matrix above. See the [manual checks](gnome.md#quick-checks).

GNOME 50.4 on Wayland (single 1920×1080 output at scale 1, Arch) was checked
with the XWayland backend on 2026-08-17. Verified by inspecting the live X
windows rather than by a screenshot: the edge strip is created per output as
`_NET_WM_WINDOW_TYPE_DOCK` with `_NET_WM_STATE_ABOVE`, spanning the full output
height at the configured width, and the shelf carries `_NET_WM_STATE_ABOVE`,
`_NET_WM_STATE_STICKY` and both skip hints. `yeet --toggle` reaches the first
instance. Summon on drag was exercised on the same session by taking ownership
of `XdndSelection` from a second X client, which is the signal a real drag
source produces: the shelf mapped within about 90 ms and unmapped again once
the pointer showed no button held. That covers the notification, the reveal and
the put-back, but not a real file-manager drag, so both summon-on-drag rows
stay partial. The global shortcut is registered by GNOME
(`<Control><Alt>y` appears under
`/org/gnome/settings-daemon/global-shortcuts/io.github.hjosugi.Yeet/`), but
delivery of the activation was not exercised. The mid-drag rows still need a
real file-manager drag, and the multi-output and fractional-scale rows need
hardware that was not attached.

GNOME 50.5 on Wayland was probed on 2026-10-04 during a real drag. Mutter's
selection window took `XdndSelection` as the drag began; over the following
15 minutes XWayland reported a single pointer position change, no XInput2 raw
motion or button events, and no release of the selection. Once the drag was
over, `TARGETS` on `XdndSelection` was refused, while the same window granted
`TARGETS` on `CLIPBOARD` for a live Wayland clipboard owner. This is why the
end of a native drag is read from `TARGETS` rather than from pointer movement.

## Scripted smoke

CI starts the GTK application under Xvfb and a headless Weston Wayland session
to cover the normal-window fallback. It also starts a headless Sway session,
requires Yeet to request `zwlr_layer_shell_v1` surfaces, and proves that the
pre-mapped hidden shelf plus edge surfaces remain alive. The Sway smoke uses
the Cairo renderer because a headless wlroots output has no real Vulkan
presentation surface.

These tests do not inject a synthetic drag and therefore do not claim to verify
`wl_data_device` handoff or real fractional rendering. Synthetic input tools
vary by compositor and should not become a flaky release gate.

## Reporting failures

Include the compositor and version, GTK version, gtk4-layer-shell version,
output layout/scales, source application and target application. Run with
`G_MESSAGES_DEBUG=all GDK_DEBUG=events` and attach the relevant log segment.
