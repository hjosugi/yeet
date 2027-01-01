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


def expect_clipboard(data):
    def matches():
        return (
            subprocess.check_output(["xsel", "--clipboard", "--output"], timeout=5)
            == data
        )

    # A key event can arrive before GTK has supplied the new clipboard offer.
    wait_for(f"clipboard did not contain {data!r}", matches)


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


def check(home, received):
    image = (
        Path(__file__).resolve().parents[1] / "tests/fixtures/browser-3x2.jpg"
    ).read_bytes()
    files = [home / f"講座 #1 v{version}.jpg" for version in [2, 3]]
    for file in files:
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
        xdo("key", "Home", "ctrl+a", "space")
        opened_window(r"v3\.jpg$")
        xdo("key", "ctrl+c")
        expect_clipboard(bytes(files[1]))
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
        assert note.read_bytes() == contents
        assert all(file.read_bytes() == image for file in files)
    finally:
        app.terminate()
        app.wait(timeout=10)


if __name__ == "__main__":
    with TemporaryDirectory() as directory, file_manager() as requests:
        check(Path(directory), requests)
