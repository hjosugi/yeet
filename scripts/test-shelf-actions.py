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


def close_preview(window):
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
    wait_for(f"clipboard did not contain {data!r}", lambda: clipboard() == data)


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


def check_readded_pin(home, state, file):
    def rows():
        return json.loads(state.read_bytes())

    subprocess.run(
        [sys.argv[1], "--toggle"], env=app_environment(home), check=True, timeout=20
    )
    window = opened_window("^Yeet$")
    xdo("sleep", "0.4", "key", "Home")
    assert rows()[0]["path"] == str(file)
    xdo("mousemove", "--window", window, "325", "74", "click", "1")
    wait_for("could not pin the first row", lambda: rows()[0]["pinned"])
    xdo("key", "Delete")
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
        xdo("mousemove", "--window", window, x, "128", "click", "1", "sleep", "0.3")

    # Pin a different revision above the selection, then use the very
    # same pixel again. Scrolling the row to the bottom changes the target.
    click("325")
    pinned = rows()
    changed = [b for a, b in zip(before, pinned) if a != b]
    assert len(changed) == 1 and changed[0] != pinned[-1]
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
        xdo("key", "Tab", "Tab", "space")
        expect_clipboard(source.encode())
        xdo("key", "ctrl+c")
        wait_for("could not copy the picture again", copied_image)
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
    contents = "A short note\n講座のメモ".encode()
    note.write_bytes(contents)
    state = home / "data/yeet/shelf.json"
    app = subprocess.Popen([sys.argv[1], note, *files], env=app_environment(home))
    try:
        window = opened_window("^Yeet$")
        xdo("sleep", "0.4", "key", "Home")
        before = state.read_bytes()
        # Let GTK copy a selection in the text preview as usual.
        xdo("key", "End", "space")
        opened_window(r"notes\.txt$")
        xdo("key", "ctrl+a", "ctrl+c")
        expect_clipboard(contents)
        close_preview(window)
        # Start with a different revision on the clipboard. Ctrl+C in the
        # preview must copy just the open file, even with all rows selected.
        xdo("key", "Home", "Down", "ctrl+c")
        expect_clipboard(bytes(files[0]))
        xdo("key", "space")
        opened_window(r"v2\.jpg$")
        close_preview(window)
        xdo("key", "Home", "ctrl+a", "space")
        opened_window(r"v3\.webp$")
        xdo("key", "ctrl+c")
        expect_clipboard(bytes(files[1]))
        # Compare adjacent revisions without closing the preview. Copies
        # must follow the displayed file even with all rows selected.
        xdo("key", "Right")
        opened_window(r"v2\.jpg$")
        xdo("key", "Right", "ctrl+c")
        expect_clipboard(bytes(files[0]))
        xdo("key", "Left")
        opened_window(r"v3\.webp$")
        xdo("key", "Left", "ctrl+c")
        expect_clipboard(bytes(files[1]))
        # The file manager can rename the open revision while the
        # preview is on screen. Its path must follow the same shelf ID.
        renamed = home / "配布用 v3.webp"
        files[1].rename(renamed)
        wait_for(
            "shelf lost a renamed revision",
            lambda: json.loads(state.read_bytes())[0]["path"] == str(renamed),
        )
        xdo("key", "ctrl+c")
        expect_clipboard(bytes(renamed))
        renamed.rename(files[1])
        wait_for("shelf lost order or identity", lambda: state.read_bytes() == before)
        close_preview(window)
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
        check_image_with_source(Path(directory))
