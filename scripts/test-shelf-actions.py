"""Run under Xvfb. Check which revision leaves Yeet through each action."""

import json
import os
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

from gi.repository import Gio, GLib


def xdo(*args):
    return subprocess.check_output(["xdotool", *args], text=True, timeout=20).strip()


def opened_window(title):
    window = xdo("search", "--onlyvisible", "--sync", "--name", title)
    xdo("windowfocus", "--sync", window)
    return window


def geometry(window):
    lines = xdo("getwindowgeometry", "--shell", window).splitlines()
    return {name: int(value) for name, value in (line.split("=") for line in lines)}


def close_dialog(window):
    xdo("key", "Escape", "sleep", "0.3", "windowfocus", "--sync", window)


def clipboard(target="UTF8_STRING"):
    result = subprocess.run(
        ["xclip", "-selection", "clipboard", "-out", "-target", target],
        capture_output=True,
        timeout=5,
    )
    return result.stdout if result.returncode == 0 else b""


def expect_clipboard(data):
    # A key event can arrive before GTK has supplied the new clipboard offer.
    wait_for(
        f"expected {len(data)} bytes on the clipboard beginning with {data[:80]!r}",
        lambda: clipboard() == data,
    )


def expect_file_clipboard(path):
    # A text field gets the path. A file manager must get exactly the same
    # revision as a single file, even if other rows are still selected.
    expect_clipboard(bytes(path))
    uris = clipboard("text/uri-list").splitlines()
    assert uris == [path.as_uri().encode()], (path, uris)


def wait_for(description, ready):
    deadline = time.monotonic() + 10
    while not ready():
        if time.monotonic() > deadline:
            raise AssertionError(description)
        GLib.MainContext.default().iteration(False)
        time.sleep(0.02)


@contextmanager
def file_manager():
    # A private bus keeps the test independent of installed portals and Files.
    display = os.environ["DISPLAY"]
    bus = Gio.TestDBus.new(Gio.TestDBusFlags.NONE)
    bus.up()
    # TestDBus clears DISPLAY and changes the bus address outside os.environ.
    os.environ["DISPLAY"] = display
    os.environ["DBUS_SESSION_BUS_ADDRESS"] = bus.get_bus_address()
    connection = Gio.bus_get_sync(Gio.BusType.SESSION)
    service = "org.freedesktop.FileManager1"
    info = Gio.DBusNodeInfo.new_for_xml(f"""
        <node><interface name="{service}">
          <method name="ShowItems"><arg type="as"/><arg type="s"/></method>
        </interface></node>""")
    received = []

    def show_items(conn, sender, path, interface, method, args, invocation):
        received.append(args.unpack()[0])
        invocation.return_value(None)

    connection.register_object(
        "/org/freedesktop/FileManager1", info.interfaces[0], show_items
    )
    owned = []
    Gio.bus_own_name_on_connection(
        connection,
        service,
        Gio.BusNameOwnerFlags.NONE,
        lambda *args: owned.append(True),
        None,
    )
    wait_for("file manager did not start", lambda: owned)
    try:
        yield received
    finally:
        bus.stop()


def app_environment(home):
    env = dict(
        os.environ,
        HOME=str(home),
        XDG_RUNTIME_DIR=str(home),
        GDK_BACKEND="x11",
        YEET_BACKEND="x11",
        GSK_RENDERER="cairo",
        GSETTINGS_BACKEND="memory",
        GTK_A11Y="none",
        G_DEBUG="fatal-criticals",
    )
    for folder in ["DATA", "CONFIG", "CACHE", "STATE"]:
        env[f"XDG_{folder}_HOME"] = str(home / folder.lower())
    return env


def toggle(home):
    subprocess.run(
        [sys.argv[1], "--toggle"], env=app_environment(home), check=True, timeout=20
    )


def check_readded_pin(home, state, file):
    def rows():
        return json.loads(state.read_bytes())

    toggle(home)
    window = opened_window("^Yeet$")
    xdo("sleep", "0.4", "key", "Home")
    assert rows()[0]["path"] == str(file)
    xdo("mousemove", "--window", window, "325", "74", "click", "1")
    wait_for("could not pin the first row", lambda: rows()[0]["pinned"])
    pinned = rows()
    # Toggling by keyboard must leave focus on that exact button, so a
    # second Space reverses the action instead of opening the preview.
    xdo("key", "ctrl+a", "Home", "Tab", "Tab")
    # Block only the atomic write in this private home. A failed edit
    # must leave the pin and button ready for the same action again.
    blocked = state.with_suffix(".json.tmp")
    blocked.mkdir()
    try:
        xdo("key", "space", "sleep", "0.4")
        assert rows() == pinned, "failed unpin changed the saved shelf"
    finally:
        blocked.rmdir()
    xdo("key", "space")
    wait_for("could not unpin by keyboard", lambda: not rows()[0]["pinned"])
    xdo("key", "space")
    wait_for("Space left the pin button", lambda: rows() == pinned)
    xdo("key", "ctrl+a")
    # Tab to Remove, then return to the list. Space should preview the
    # pinned revision, even if the pointer never moved to a different row.
    for action in [
        ("mousemove", "--window", window, "130", "80", "click", "1"),
        ("key", "ctrl+a"),
    ]:
        xdo("key", "Home", "Tab", "Tab", "Tab", *action, "key", "space", "sleep", "0.3")
        assert rows() == pinned, "Space activated a stale row button"
        opened_window(r"v3\.webp$")
        close_dialog(window)
    # Explicit keyboard activation of the button must still work.
    xdo("key", "Home", "Tab", "Tab", "Tab", "space")
    wait_for("could not remove the pin", lambda: len(rows()) == 2)
    subprocess.run(
        [sys.argv[1], file], env=app_environment(home), check=True, timeout=20
    )
    wait_for("could not re-add the same file", lambda: len(rows()) == 3)
    expected = rows()
    assert expected[0]["path"] == str(file) and not expected[0]["pinned"]
    expected[0]["pinned"] = True
    xdo("windowfocus", "--sync", window, "key", "ctrl+z")
    wait_for(
        "Undo must recover the pin on the re-added row", lambda: rows() == expected
    )
    # The pin jump stays in place even when the whole list fits on screen.
    xdo("key", "End", "ctrl+c")
    expect_clipboard(os.fsencode(expected[-1]["path"]))
    xdo("mousemove", "--window", window, "342", "24", "click", "1", "key", "ctrl+c")
    expect_clipboard(bytes(file))


def check_scrolled_actions(home, state):
    def rows():
        return json.loads(state.read_bytes())

    reports = [home / f"report-{i:03}.txt" for i in range(32)]
    for report in reports:
        report.touch()
    subprocess.run(
        [sys.argv[1], *reports], env=app_environment(home), check=True, timeout=20
    )
    window = opened_window("^Yeet$")
    xdo("key", "End", "sleep", "0.4")
    before = rows()
    assert len(before) == len(reports) + 3

    def click(x):
        # End aligns the list to the bottom. The first report's buttons
        # center at y=105..116 across GTK 4.14–4.24 with the two-line footer.
        xdo("mousemove", "--window", window, x, "110", "click", "1", "sleep", "0.3")

    # Pin a different revision above the selection, then use the very
    # same pixel again. Scrolling the row to the bottom changes the target.
    click("325")
    pinned = rows()
    changed = [b for a, b in zip(before, pinned) if a != b]
    assert len(changed) == 1 and changed[0]["pinned"] and changed[0] != pinned[-1]
    target = changed[0]["id"]
    xdo("key", "ctrl+c")
    expect_clipboard(os.fsencode(changed[0]["path"]))
    click("325")
    assert rows() == before, "pin moved out from under the pointer"

    # The row button only removes that item, even with everything selected.
    # Undo must restore both the selection and the position in the list.
    xdo("key", "ctrl+a")
    click("372")
    assert rows() == [row for row in before if row["id"] != target]
    xdo("key", "ctrl+z", "sleep", "0.3")
    assert rows() == before
    click("325")
    assert rows() == pinned, "Undo jumped to the start of the selection"
    xdo("key", "Delete")
    wait_for("pin changed a multi-selection", lambda: not rows())
    xdo("key", "ctrl+z")
    wait_for("Undo lost the pinned selection", lambda: rows() == pinned)


def check_preview_return(home, app, shelf):
    def visible():
        return set(xdo("search", "--onlyvisible", "--pid", str(app.pid)).splitlines())

    xdo("key", "Home", "mousemove", "--window", shelf, "130", "80")
    base = visible()
    xdo("key", "space")
    preview = opened_window(r"v3\.webp$")
    # A short title is visible in full. Repeating it in a tooltip
    # obscures the top of the preview when it opens under the mouse.
    center = geometry(preview)["WIDTH"] // 2
    xdo("mousemove", "--window", preview, str(center), "24", "sleep", "1.2")
    assert visible() == base | {preview}, "a redundant title covered the preview"
    xdo("mousemove", "--window", shelf, "130", "80")
    # Put the preview over the stationary pointer even on a wide Xvfb screen.
    pos = geometry(shelf)
    left, top = pos["X"] - 300, pos["Y"] - 60
    xdo("windowmove", preview, str(left), str(top), "sleep", "0.3", "key", "Right")
    opened_window(r"v2\.jpg$")
    close_dialog(shelf)
    # XWayland can send a timestamped motion at the same coordinates
    # when the preview uncovers the row under the stationary pointer.
    xdo("mousemove", "--window", shelf, "130", "80")
    time.sleep(1.2)
    assert visible() == base, "a stale tooltip covered the chosen revision"
    xdo("mousemove", "--window", shelf, "144", "81")
    wait_for("moving the pointer did not restore tooltips", lambda: visible() - base)

    # Returning focus to the shelf must not leave a different revision
    # visible over the row that will receive the next keyboard shortcut.
    xdo("key", "space")
    preview = opened_window(r"v2\.jpg$")
    xdo("windowfocus", "--sync", shelf)
    wait_for(
        "old preview kept covering the active shelf", lambda: preview not in visible()
    )
    xdo("key", "Home", "space")
    preview = opened_window(r"v3\.webp$")
    toggle(home)
    wait_for("preview outlived the shelf", lambda: not {shelf, preview} & visible())
    toggle(home)
    opened_window("^Yeet$")
    wait_for("old preview returned with the shelf", lambda: visible() == base)


def check_repeat_remove(home):
    # A newly visible Undo must not move Pin underneath a second click
    # at the same screen coordinates. Force large text on the left edge.
    config = home / "config/yeet/settings.json"
    config.parent.mkdir(parents=True)
    config.write_text(
        json.dumps({"edge": "left", "auto_hide": False, "language": "english"})
    )
    files = [home / f"{i}.txt" for i in range(12)]
    for path in files:
        path.write_text(path.name)
    state = home / "data/yeet/shelf.json"

    def rows():
        return json.loads(state.read_bytes())

    css = home / "config/gtk-4.0/gtk.css"
    css.parent.mkdir(parents=True)
    css.write_text("window { font-size: 26px; }")
    app = subprocess.Popen([sys.argv[1], *files], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        xdo("sleep", "0.6", "key", "Home", "ctrl+a", "sleep", "0.3")
        rect = geometry(window)
        before = rows()
        assert rect["WIDTH"] > 400, "large-text fixture did not expand the shelf"
        assert len(before) == len(files)
        # The fourth Tab leaves the row buttons and focuses a different
        # revision. Check both the selection there and its anchor on return.
        expected = [Path(row["path"]).as_uri().encode() for row in before[:3]]
        for steps in [1, 3, 4, 7]:
            forward = ["Tab"] * steps
            back = ["shift+Tab"] * steps
            xdo("key", "Home", "shift+Down", *forward, "ctrl+c", "sleep", "0.3")
            assert clipboard("text/uri-list").splitlines() == expected[:2], f"Tab {steps} lost a row"
            xdo("key", *back, "ctrl+c", "sleep", "0.3")
            assert clipboard("text/uri-list").splitlines() == expected[:2], "Shift+Tab lost a row"
            xdo("key", "shift+Down", "ctrl+c", "sleep", "0.3")
            assert clipboard("text/uri-list").splitlines() == expected, "Tab lost the range anchor"
        xdo("key", "Home", "shift+Down", "ctrl+Tab", "ctrl+c", "sleep", "0.3")
        assert clipboard("text/uri-list").splitlines() == expected[:2], "Ctrl+Tab lost a row"
        xdo("key", "Home", "ctrl+a", "sleep", "0.3")
        x = rect["X"] + rect["WIDTH"] - 35
        y = rect["Y"] + 87
        # No intervening motion. GTK must target each newly displayed row.
        xdo("mousemove", str(x), str(y))
        for removed in range(1, 7):
            xdo("click", "1")
            wait_for(f"missed Remove {removed}", lambda: rows() == before[removed:])
            assert geometry(window) == rect, "Undo shifted the row controls"
        for removed in reversed(range(6)):
            xdo("key", "ctrl+z")
            wait_for("Undo lost order or pins", lambda: rows() == before[removed:])
        assert all(path.read_text() == path.name for path in files)
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_notice_target(home, large=True):
    # A tall copy message can recenter the whole shelf. Even at normal size
    # the last rows can move when the list is scrolled to the end.
    config = home / "config/yeet/settings.json"
    config.parent.mkdir(parents=True)
    language = "english" if large else "japanese"
    config.write_text(json.dumps({"language": language, "auto_hide": False}))
    css = home / "config/gtk-4.0/gtk.css"
    css.parent.mkdir(parents=True)
    css.write_text("window { font-size: %dpx; }" % (26 if large else 13))
    state = home / "data/yeet/shelf.json"
    files = [home / f"report-{i}.txt" for i in range(8 if large else 6)]
    for file in files:
        file.write_text(file.name)
    entries = [{"path": str(file), "pinned": False} for file in files]
    folder = state.parent / "snippets"
    folder.mkdir(parents=True)
    url = "https://example.org/programme?day=sat&lang=ja"
    link = folder / "programme.url"
    link.write_text(f"[InternetShortcut]\nURL={url}\n")
    note = folder / "note.txt"
    note.write_text("Registration opens at 2 pm.")
    entries += [
        dict(path=str(link), pinned=False, managed=True, name="Workshop programme", source_uri=url),
        dict(path=str(note), pinned=False, managed=True, mime_type="text/plain"),
    ]
    target = 1 if large else -2
    entries[target]["pinned"] = True
    state.write_text(json.dumps(entries))
    app = subprocess.Popen([sys.argv[1]], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        keys = ("Home", "ctrl+a") if large else ("End", "shift+Up")
        xdo("sleep", "0.6")
        rect = geometry(window)
        xdo("key", *keys, "sleep", "0.3")
        assert geometry(window) == rect, "selection resized the shelf"
        x = rect["X"] + rect["WIDTH"] - 75
        y = rect["Y"] + (133 if large else 220)
        xdo("mousemove", str(x), str(y))

        def check_pins(expected):
            rows = json.loads(state.read_bytes())
            assert [row["path"] for row in rows] == [entry["path"] for entry in entries]
            pins = [row["path"] for row in rows if row["pinned"]]
            assert pins == expected, (pins, expected, rect, x, y)

        for delay in ("0.4", "4.3"):
            xdo("key", "ctrl+c", "sleep", delay)
            assert geometry(window) == rect, "copy resized the shelf"
            if not large:
                expect_clipboard(f"{url}\n{note.read_text()}".encode())
            xdo("click", "1", "sleep", "0.4")
            check_pins([])
            xdo("click", "1", "sleep", "0.4")
            check_pins([entries[target]["path"]])
            assert geometry(window) == rect, "click shifted the pin"
        if large:
            # A layout pass between a fast press and release can inject
            # motion with no button down. Check *each* click, since two
            # missed toggles leave the final state looking correct.
            for i in range(24):
                xdo("mousedown", "1", "mouseup", "1")
                pinned = i % 2 == 1
                wait_for(
                    f"missed Pin click {i + 1}",
                    lambda: json.loads(state.read_bytes())[target]["pinned"] == pinned,
                )
            # Cancelling a button press must not start a file transfer.
            # A failed drag of this mixed selection would show a notice,
            # moving a different pin under the pointer on the next click.
            for offset in (75, 35, 115):
                xdo(
                    "mousemove", str(rect["X"] + rect["WIDTH"] - offset), str(y),
                    "mousedown", "1", "sleep", "0.1", "mousemove", "0", "0",
                    "sleep", "0.2", "mouseup", "1", "sleep", "0.3",
                )
                check_pins([entries[target]["path"]])
                assert geometry(window) == rect, "dragging off a button started a transfer"
            xdo("mousemove", str(x), str(y), "click", "1", "sleep", "0.3")
            check_pins([])
            xdo("click", "1", "sleep", "0.3")
            check_pins([entries[target]["path"]])
        xdo("mousemove", "0", "0")
        if not large:
            # After Undo the two rows still fit. If only the first one
            # is visible, the same position pins its neighbour instead.
            xdo("key", "End", "shift+Up", "Delete", "sleep", "0.4")
            assert len(json.loads(state.read_bytes())) == len(entries) - 2
            xdo("key", "ctrl+z", "sleep", "0.5", "key", "ctrl+c")
            expect_clipboard(f"{url}\n{note.read_text()}".encode())
            xdo("mousemove", str(x), str(y), "click", "1", "sleep", "0.4")
            check_pins([])
            xdo("mousemove", "0", "0")
            xdo("key", "End", "Up", "space")
            opened_window("^Workshop programme$")
            xdo("sleep", "0.3", "key", "ctrl+c")
            expect_clipboard(url.encode())
            close_dialog(window)
            xdo("key", "shift+Down", "shift+F10", "sleep", "0.3", "key", "Return")
            expect_clipboard(f"{url}\n{note.read_text()}".encode())
        assert note.read_text() == "Registration opens at 2 pm."
        assert link.read_text() == f"[InternetShortcut]\nURL={url}\n"
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_preview_target(home):
    # At large text sizes the hint wraps but the confirmation fits on
    # one line. Copying must not move the arrow out from under a click.
    css = home / "config/gtk-4.0/gtk.css"
    css.parent.mkdir(parents=True)
    css.write_text("window { font-size: 26px; }")
    config = home / "config/yeet/settings.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps({"language": "english", "auto_hide": False}))
    files = [home / f"edition-{i}.png" for i in range(2)]
    broken = home / "unreadable.png"
    broken.write_bytes(b"not an image")
    icon = Path(__file__).resolve().parents[1] / "assets/icons/yeet-16.png"
    for path in files:
        path.write_bytes(icon.read_bytes())
    app = subprocess.Popen([sys.argv[1], broken, *files], env=app_environment(home))
    try:
        opened_window("^Yeet$")
        xdo("sleep", "0.5", "key", "Home", "space")
        preview = opened_window(r"edition-1\.png$")
        # On a wide X server a 720px preview can fit the hint on one
        # line. Force the narrow layout and verify the click before copy.
        xdo("windowsize", preview, "560", "460", "sleep", "0.4")
        assert xdo("getwindowname", preview) == f"{home.name} · {files[1].name}"
        rect = geometry(preview)
        x = str(rect["WIDTH"] - 28)
        y = str(rect["HEIGHT"] - 54)
        xdo("mousemove", "--window", preview, x, y, "click", "1")
        wait_for(
            "pointer missed the arrow before copy",
            lambda: xdo("getwindowname", preview) == f"{home.name} · {files[0].name}",
        )
        xdo("key", "Left")
        wait_for(
            "could not return to the first image",
            lambda: xdo("getwindowname", preview) == f"{home.name} · {files[1].name}",
        )
        xdo("key", "ctrl+c", "sleep", "0.3")
        expect_file_clipboard(files[1])
        xdo("click", "1")
        wait_for(
            "copy moved the next-image button",
            lambda: xdo("getwindowname", preview) == f"{home.name} · {files[0].name}",
        )
        xdo("key", "ctrl+c")
        expect_file_clipboard(files[0])
        # An inline error still allows browsing. It must not look like
        # a successfully decoded image to a window switcher or package test.
        xdo("key", "Right")
        wait_for(
            "broken image was reported as a valid preview",
            lambda: xdo("getwindowname", preview)
            == f"Could not preview this item — {home.name} · {broken.name}",
        )
        xdo("key", "Left")
        wait_for(
            "error title persisted on a valid image",
            lambda: xdo("getwindowname", preview) == f"{home.name} · {files[0].name}",
        )
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_missing_selection(home):
    # Losing the selected original in another app must not redirect the
    # next shortcut to an unrelated row, even after reopening the shelf.
    trash = home / "data/Trash/files"
    trash.mkdir(parents=True)
    paths = [home / name for name in ("notes.txt", "予告.txt", "時刻表.txt")]
    for path in paths:
        path.write_text(path.name)
    marker, neighbour, selected = paths
    away = trash / selected.name
    state = home / "data/yeet/shelf.json"
    app = subprocess.Popen([sys.argv[1], *paths], env=app_environment(home))
    try:
        opened_window("^Yeet$")
        xdo("sleep", "0.5", "key", "End", "ctrl+c")
        expect_file_clipboard(marker)
        before = json.loads(state.read_bytes())
        remaining = before[1:]
        assert [row["path"] for row in before] == list(map(str, reversed(paths)))

        def check_disarmed():
            xdo("key", "ctrl+c", "sleep", "0.3")
            assert clipboard() == bytes(marker), "Ctrl+C copied the neighbour of a missing file"
            windows = xdo("search", "--onlyvisible", "--pid", str(app.pid))
            for key in ("space", "Return"):
                xdo("key", key, "sleep", "0.3")
                assert xdo("search", "--onlyvisible", "--pid", str(app.pid)) == windows, (
                    f"{key} opened an unrelated file"
                )
            xdo("key", "Delete", "sleep", "0.3")
            assert json.loads(state.read_bytes()) == remaining, "Delete removed the neighbour"

        xdo("key", "Home")
        selected.rename(away)
        wait_for("missing original still listed", lambda: json.loads(state.read_bytes()) == remaining)
        check_disarmed()
        xdo("key", "Escape", "sleep", "0.4")
        toggle(home)
        opened_window("^Yeet$")
        xdo("sleep", "0.4")
        check_disarmed()
        xdo("key", "Down", "ctrl+c")
        expect_file_clipboard(neighbour)
        away.rename(selected)
        xdo("key", "ctrl+z")
        wait_for("original selection not restored", lambda: json.loads(state.read_bytes()) == before)
        xdo("key", "ctrl+c")
        expect_file_clipboard(selected)

        # Preserve other rows the user actually selected.
        xdo("key", "End", "shift+Up")
        neighbour.unlink()
        wait_for("missing row retained", lambda: len(json.loads(state.read_bytes())) == 2)
        xdo("key", "ctrl+c")
        expect_file_clipboard(marker)
        assert marker.read_text() == marker.name and selected.read_text() == selected.name
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_saved_position(home):
    # Simulate returning from a wider display. Merely showing the shelf
    # should keep the position chosen on that display.
    width, _ = map(int, xdo("getdisplaygeometry").split())
    config = home / "config/yeet/settings.json"
    config.parent.mkdir(parents=True)
    original = json.dumps({"shelf_position": [width + 90, 60], "auto_hide": False})
    config.write_text(original)

    def saved():
        return json.loads(config.read_bytes())["shelf_position"]

    def reopen():
        time.sleep(0.4)
        toggle(home)
        window = opened_window("^Yeet$")
        time.sleep(0.4)
        return window

    @contextmanager
    def grip(window):
        x = str(geometry(window)["WIDTH"] // 2)
        xdo("mousemove", "--window", window, x, "15", "mousedown", "1", "sleep", "0.1")
        try:
            yield
        finally:
            xdo("mouseup", "1")

    app = subprocess.Popen([sys.argv[1], "--toggle"], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        time.sleep(0.8)
        rect = geometry(window)
        assert 0 <= rect["X"] <= width - rect["WIDTH"]
        assert config.read_text() == original, "clamping replaced the saved position"
        with grip(window):
            pass
        time.sleep(0.3)
        assert config.read_text() == original, "clicking the grip saved a new position"
        # Stand in for the window manager on Xvfb. Interrupt one move by
        # hiding the shelf, then try twice without hiding between moves.
        with grip(window):
            xdo("windowmove", window, "35", "70", "sleep", "0.35")
            assert config.read_text() == original, "saved while the grip was still held"
            toggle(home)
        window = reopen()
        assert config.read_text() == original, "hiding mid-move saved a new position"
        assert geometry(window)["X"] == rect["X"]
        # Block the atomic write, even when tests run as root. A failed
        # move must not take effect on the next reveal or poison a retry.
        blocked = config.with_name("settings.json.tmp")
        blocked.mkdir()
        with grip(window):
            xdo("windowmove", window, "25", "50")
        time.sleep(0.4)
        toggle(home)
        window = reopen()
        assert config.read_text() == original
        assert geometry(window)["X"] == rect["X"], "kept the position that failed to save"
        blocked.rmdir()
        for x, y in [(35, 70), (60, 45)]:
            with grip(window):
                xdo("windowmove", window, str(x), str(y))
            wait_for("the end of the move was lost", lambda: saved() == [x, y])
        xdo("windowmove", window, "90", "80", "sleep", "0.8", "key", "Escape")
        time.sleep(0.4)
        assert saved() == [60, 45], "a move without the grip replaced the saved position"

        # A drop or command-line addition updates the visible shelf. Even
        # after it resizes, it belongs on the edge that opened it. Only
        # reopening it explicitly should return to the saved position.
        xdo("mousemove", str(width - 2), "180", "click", "1")
        window = opened_window("^Yeet$")
        time.sleep(0.5)
        edge = geometry(window)
        right = edge["X"] + edge["WIDTH"]
        assert width - 16 <= right < width, edge
        extra = home / "add while open.txt"
        extra.write_text("extra")
        subprocess.run([sys.argv[1], extra], env=app_environment(home), check=True)
        rows = json.loads((home / "data/yeet/shelf.json").read_bytes())
        assert [row["path"] for row in rows] == [str(extra)]
        xdo("windowsize", window, str(edge["WIDTH"] + 30), str(edge["HEIGHT"]))
        time.sleep(0.6)
        larger = geometry(window)
        assert larger["WIDTH"] > edge["WIDTH"], larger
        assert larger["X"] + larger["WIDTH"] == right, (edge, larger)
        assert saved() == [60, 45]
        toggle(home)
        window = reopen()
        reopened = geometry(window)
        assert [reopened["X"], reopened["Y"]] == saved(), reopened
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_failed_writes(home):
    # Block just the atomic rename destination in this private profile.
    # Retrying the very same key must act on the original selection or value.
    config = home / "config/yeet/settings.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps({"language": "english", "summon_on_drag": True}))
    state = home / "data/yeet/shelf.json"
    files = [home / name for name in ("first.txt", "second.txt", "third.txt")]
    for file in files:
        file.write_text(file.stem)
    app = subprocess.Popen([sys.argv[1], *files], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        xdo("sleep", "0.5", "key", "Home", "shift+Down")
        before = state.read_bytes()
        blocked = state.with_suffix(".json.tmp")
        blocked.mkdir()
        xdo("key", "Delete", "sleep", "0.4")
        assert state.read_bytes() == before
        blocked.rmdir()
        xdo("key", "Delete")
        wait_for("retry did not remove both rows", lambda: len(json.loads(state.read_bytes())) == 1)
        one = state.read_bytes()
        blocked.mkdir()
        xdo("key", "ctrl+z", "sleep", "0.4")
        assert state.read_bytes() == one
        blocked.rmdir()
        xdo("key", "ctrl+z")
        wait_for("retry did not undo both removals", lambda: state.read_bytes() == before)
        # The grip is before the list. Only it should consume the arrows
        # as a move. Failed saves must keep the shelf where it was.
        start = geometry(window)
        xdo("key", "Home", "shift+Tab")
        blocked = config.with_suffix(".json.tmp")
        blocked.mkdir()
        xdo("key", "Left", "sleep", "0.4")
        assert geometry(window)["X"] == start["X"]
        assert "shelf_position" not in json.loads(config.read_bytes())
        blocked.rmdir()
        xdo("key", "Left")
        moved = [start["X"] - 16, start["Y"]]
        wait_for("arrow did not move the grip", lambda: geometry(window)["X"] == moved[0])
        xdo("key", "Tab", "Down", "sleep", "0.3")
        assert json.loads(config.read_bytes())["shelf_position"] == moved
        assert geometry(window)["Y"] == moved[1]
        xdo("sleep", "0.5", "mousemove", "--window", window, "250", "330", "click", "1")
        opened_window("^Yeet Settings$")
        blocked = config.with_suffix(".json.tmp")
        blocked.mkdir()
        xdo("sleep", "0.4", "key", "space", "sleep", "0.5")
        assert json.loads(config.read_bytes())["summon_on_drag"]
        blocked.rmdir()
        xdo("key", "space")
        wait_for(
            "retry did not turn off automatic display",
            lambda: not json.loads(config.read_bytes())["summon_on_drag"],
        )
        assert state.read_bytes() == before
        assert all(file.read_text() == file.stem for file in files)
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_temporary_selection(home):
    # Two revisions are already saved. The temporary shelf contains only
    # the final version, which will be merged into the second saved row.
    draft, final = [home / folder / "Workshop.txt" for folder in ("draft", "final")]
    for path in (draft, final):
        path.parent.mkdir()
        path.write_text(path.parent.name)
    config = home / "config/yeet/settings.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps({"language": "english", "restore_shelf": False}))
    state = home / "data/yeet/shelf.json"
    state.parent.mkdir(parents=True)
    state.write_text(json.dumps([{"path": str(draft)}, {"path": str(final), "pinned": True}]))
    app = subprocess.Popen([sys.argv[1], final], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        xdo("sleep", "0.4", "mousemove", "--window", window, "250", "330", "click", "1")
        opened_window("^Yeet Settings$")
        xdo("sleep", "0.4", "key", "Tab", "Tab", "space")
        wait_for("shelves were not combined", lambda: json.loads(config.read_bytes())["restore_shelf"])
        close_dialog(window)
        xdo("key", "ctrl+c")
        expect_file_clipboard(final)
        rows = json.loads(state.read_bytes())
        assert [row["path"] for row in rows] == [str(draft), str(final)]
        assert rows[1]["pinned"]
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_temporary_undo(home):
    # The temporary shelf notice takes several lines at double text size.
    # It used to clip Restore. Actually click it rather than sending Ctrl+Z.
    style = home / "config/gtk-4.0/gtk.css"
    style.parent.mkdir(parents=True)
    # Scale the viewport's em units with the labels as GTK does on the
    # desktop. Scaling only labels makes the hit area depend on the font.
    style.write_text("window, label, text { font-size: 28px; }")
    config = home / "config/yeet/settings.json"
    config.parent.mkdir()
    config.write_text(json.dumps({"restore_shelf": False, "auto_hide": False}))
    files = [home / f"meeting-{i}.txt" for i in range(5)]
    for file in files:
        file.touch()
    app = subprocess.Popen([sys.argv[1], *files], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        xdo("sleep", "0.5", "key", "ctrl+a", "Delete", "sleep", "0.4")
        rect = geometry(window)
        # Restore is centered in the list above the notice and toolbar.
        x, y = rect["WIDTH"] // 2, rect["HEIGHT"] // 3
        xdo("mousemove", "--window", window, str(x), str(y), "click", "1")
        xdo("sleep", "0.4", "key", "Home", "ctrl+c")
        expect_clipboard(bytes(files[-1]))
        assert not (home / "data/yeet/shelf.json").exists()
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_partial_preview(home):
    original = home / "Minutes" / "long.txt"
    original.parent.mkdir()
    prefix = ("記事\n" + "Registration opens at 2 pm.\n" * 9400).encode()
    visible = prefix[: 256 * 1024 - 1]
    contents = visible + "続き".encode()
    original.write_bytes(contents)
    app = subprocess.Popen([sys.argv[1], original], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        xdo("sleep", "0.4", "key", "Home", "space")
        opened_window(r"^Partial preview .*Minutes .*long\.txt$")
        xdo("sleep", "0.3", "key", "shift+Right", "ctrl+c")
        expect_clipboard("記".encode())
        xdo("key", "shift+Right")
        expect_clipboard("記".encode())
        xdo("key", "ctrl+c")
        expect_clipboard("記事".encode())
        # Neither a split UTF-8 character nor the continuation hint is text.
        xdo("key", "ctrl+End", "ctrl+a", "ctrl+c")
        expect_clipboard(visible)
        xdo("key", "ctrl+Home", "ctrl+c")
        expect_file_clipboard(original)
        close_dialog(window)
        assert original.read_bytes() == contents
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_paste(home):
    original = home / "notes.txt"
    text = "Registration closes tomorrow.\n締切は明日です。🍵".encode()
    original.write_bytes(text)
    state = home / "data/yeet/shelf.json"
    app = subprocess.Popen([sys.argv[1], original], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        xdo("sleep", "0.4", "key", "Home", "space")
        preview = opened_window(r"notes\.txt$")
        before = state.read_bytes()
        xdo("sleep", "0.3", "key", "ctrl+a", "ctrl+c")
        expect_clipboard(text)
        # A click in an existing selection is not a drag.
        xdo("mousemove", "--window", preview, "70", "70", "click", "1", "key", "ctrl+c")
        expect_clipboard(bytes(original))
        xdo("key", "ctrl+a", "ctrl+c")
        expect_clipboard(text)
        xdo("key", "ctrl+v", "sleep", "0.2")
        close_dialog(window)
        xdo("key", "ctrl+shift+v", "sleep", "0.2")
        assert state.read_bytes() == before, "unexpected capture outside shelf Ctrl+V"
        blocked = state.with_suffix(".json.tmp")
        blocked.mkdir()
        xdo("key", "ctrl+v", "sleep", "0.5")
        assert state.read_bytes() == before
        assert not list((state.parent / "snippets").iterdir())
        blocked.rmdir()
        xdo("key", "ctrl+v")
        wait_for("shelf paste", lambda: len(json.loads(state.read_bytes())) == 2)
        snippet, file = json.loads(state.read_bytes())
        assert file["path"] == str(original) and snippet["managed"]
        assert original.read_bytes() == Path(snippet["path"]).read_bytes() == text
        xdo("sleep", "0.3", "key", "ctrl+a", "ctrl+c")
        uris = [Path(item["path"]).as_uri().encode() for item in (snippet, file)]
        wait_for("mixed selection", lambda: clipboard("text/uri-list").splitlines() == uris)
        assert not clipboard(), "mixed selection exposed private paths as text"
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_image_with_source(home):
    file = home / "picture.png"
    icon = Path(__file__).resolve().parents[1] / "assets/icons/yeet-16.png"
    file.write_bytes(icon.read_bytes())
    source = "https://example.org/lectures/images?session=3&revision=4"
    item = {
        "path": str(file),
        "managed": True,
        "mime_type": "image/png",
        "source_uri": source,
    }
    state = home / "data/yeet/shelf.json"
    state.parent.mkdir(parents=True)
    state.write_text(json.dumps([item]))
    app = subprocess.Popen([sys.argv[1]], env=app_environment(home))
    try:
        opened_window("^Yeet$")
        xdo("sleep", "0.4", "key", "Home", "space")
        opened_window(r"picture\.png$")

        def copied_image():
            png = clipboard("image/png")
            # PNG metadata can change when GTK encodes the clipboard image.
            return (
                png.startswith(b"\x89PNG\r\n\x1a\n")
                and png[16:24] == file.read_bytes()[16:24]
            )

        xdo("key", "ctrl+c")
        wait_for("Ctrl+C copied the attribution instead of the picture", copied_image)
        # Alternate between a selection, the complete address and the
        # picture before the previous success message would have expired.
        xdo("key", "Tab", "ctrl+End", "shift+Left", "shift+Left", "shift+Left", "ctrl+c")
        expect_clipboard(b"n=4")
        xdo("key", "Tab", "space")
        expect_clipboard(source.encode())
        xdo("key", "ctrl+c")
        wait_for("could not copy the picture again", copied_image)
    finally:
        app.terminate()
        app.wait(timeout=10)


def check_local_copy_menu(path):
    # Copy file/folder offers both the URI and the path, just like Ctrl+C.
    # Copy path only must replace the offer even though the text is identical.
    xdo("key", "Home", "shift+F10", "sleep", "0.3", "key", "Down", "Down", "Return")
    expect_file_clipboard(path)
    xdo("key", "shift+F10", "sleep", "0.3", "key", "Down", "Down", "Down", "Return")
    wait_for("Copy path still offers a file", lambda: not clipboard("text/uri-list"))
    expect_clipboard(bytes(path))


def check_folder(home):
    # Record what a file manager needs to bring the folder to the front
    # on X11. Keep the desktop entry and association in this test home.
    folder = home / "講座の資料 #1"
    folder.mkdir()
    applications = home / "data/applications"
    applications.mkdir(parents=True)
    (home / "config").mkdir()
    (home / "config/mimeapps.list").write_text(
        "[Default Applications]\ninode/directory=test-files.desktop;\n"
    )
    (home / "open.sh").write_text(
        'printf "%s\\n%s\\n" "$1" "$DESKTOP_STARTUP_ID" > "$HOME/request"\n'
    )
    (applications / "test-files.desktop").write_text(
        "[Desktop Entry]\nType=Application\nName=Files\nStartupNotify=true\n"
        f'Exec=/bin/sh "{home}/open.sh" %f\nMimeType=inode/directory;\n'
    )
    app = subprocess.Popen([sys.argv[1], folder], env=app_environment(home))
    try:
        opened_window("^Yeet$")
        xdo("sleep", "0.4")
        check_local_copy_menu(folder)
        xdo("key", "Home", "space")
        request = home / "request"
        wait_for("folder did not open", lambda: request.exists() and request.stat().st_size)
        path, startup_id = request.read_text().splitlines()
        assert path == str(folder) and startup_id, "folder opened without activation"
    finally:
        app.terminate()
        app.wait(timeout=10)


def check(home, received):
    fixtures = Path(__file__).resolve().parents[1] / "tests/fixtures"
    files = [home / "講座 #1 v2.jpg", home / "講座 #1 v3.webp"]
    originals = [(fixtures / f"browser-3x2{file.suffix}").read_bytes() for file in files]
    for file, image in zip(files, originals):
        file.write_bytes(image)
    note = home / "notes.txt"
    contents = "Short note\n講座のメモ".encode()
    note.write_bytes(contents)
    state = home / "data/yeet/shelf.json"
    app = subprocess.Popen([sys.argv[1], note, *files], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        xdo("sleep", "0.4", "key", "Home")
        before = state.read_bytes()
        # From the last row, tab past its three actions to the fourth
        # footer button (Clear). Ctrl+A must bring focus back to the list.
        xdo("key", "End", *(["Tab"] * 7), "ctrl+a", "space", "sleep", "0.3")
        assert state.read_bytes() == before, "Space cleared the shelf after Select All"
        opened_window(r"notes\.txt$")
        close_dialog(window)
        # Switch between a read-only selection and the whole file path
        # without re-opening the preview or touching the pointer.
        xdo("key", "End", "space")
        opened_window(r"notes\.txt$")
        xdo("key", "ctrl+Home", "ctrl+shift+Right", "ctrl+c")
        expect_clipboard(b"Short")
        xdo("key", "ctrl+End", "shift+Left", "ctrl+c")
        expect_clipboard("モ".encode())
        xdo("key", "ctrl+Home", "ctrl+c")
        expect_file_clipboard(note)
        xdo("key", "ctrl+a", "ctrl+c")
        expect_clipboard(contents)
        close_dialog(window)
        check_preview_return(home, app, window)
        # Start with a different revision on the clipboard. Ctrl+C in the
        # preview must copy just the open file, even with all rows selected.
        xdo("key", "Home", "Down", "ctrl+c")
        expect_file_clipboard(files[0])
        xdo("key", "space")
        opened_window(r"v2\.jpg$")
        close_dialog(window)
        xdo("key", "Home", "ctrl+a", "space")
        opened_window(r"v3\.webp$")
        xdo("key", "ctrl+c")
        expect_file_clipboard(files[1])
        # Compare adjacent revisions without closing the preview. Copies
        # must follow the displayed file even with all rows selected.
        xdo("key", "Right")
        opened_window(r"v2\.jpg$")
        xdo("key", "Right", "ctrl+c")
        expect_file_clipboard(files[0])
        xdo("key", "Left")
        opened_window(r"v3\.webp$")
        xdo("key", "Left", "ctrl+c")
        expect_file_clipboard(files[1])
        # Tab from the picture to Next. At the end, Enter should neither
        # reverse the direction nor close the preview.
        xdo("key", "Tab", "Return", "sleep", "0.4")
        opened_window(r"v2\.jpg$")
        xdo("key", "Return", "sleep", "0.4", "key", "ctrl+c")
        expect_file_clipboard(files[0])
        xdo("key", "Left")
        preview = opened_window(r"v3\.webp$")
        # Two keystrokes can arrive before the next frame. The first
        # must not detach the widget that will receive the second.
        for _ in range(4):
            xdo("key", "--delay", "1", "Right", "Left", "ctrl+c", "sleep", "0.15")
            assert xdo("getwindowname", preview).endswith(files[1].name)
            expect_file_clipboard(files[1])
        # The file manager can rename the open revision while the
        # preview is on screen. Its path must follow the same shelf ID.
        renamed = home / "配布用 v3.webp"
        files[1].rename(renamed)
        wait_for(
            "shelf lost a renamed revision",
            lambda: json.loads(state.read_bytes())[0]["path"] == str(renamed),
        )
        xdo("key", "ctrl+c")
        expect_file_clipboard(renamed)
        renamed.rename(files[1])
        wait_for("shelf lost order or identity", lambda: state.read_bytes() == before)
        close_dialog(window)
        xdo("key", "End", "ctrl+c")
        expect_file_clipboard(note)
        check_local_copy_menu(files[1])
        xdo("key", "Home", "shift+F10", "sleep", "0.4", "key", "Down", "Return")
        wait_for("Reveal did not request ShowItems", lambda: received)
        assert received == [[files[1].as_uri()]], received

        def hidden():
            visible = xdo("search", "--onlyvisible", "--pid", str(app.pid))
            return window not in visible.splitlines()

        wait_for("shelf still covers the file", hidden)
        assert app.poll() is None and state.read_bytes() == before
        check_readded_pin(home, state, files[1])
        check_scrolled_actions(home, state)
        assert note.read_bytes() == contents
        assert [file.read_bytes() for file in files] == originals
    finally:
        app.terminate()
        app.wait(timeout=10)


if __name__ == "__main__":
    with TemporaryDirectory() as directory, file_manager() as requests:
        check(Path(directory), requests)
    with TemporaryDirectory() as directory, file_manager():
        check_preview_target(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_image_with_source(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_paste(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_partial_preview(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_temporary_undo(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_temporary_selection(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_folder(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_missing_selection(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_saved_position(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_repeat_remove(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_notice_target(Path(directory))
    with TemporaryDirectory() as directory, file_manager():
        check_notice_target(Path(directory), large=False)
    with TemporaryDirectory() as directory, file_manager():
        check_failed_writes(Path(directory))
