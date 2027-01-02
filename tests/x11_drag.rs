//! Exercise a real GTK drag under Xvfb. A target can accept the pointer,
//! read the selection and then disappear without sending XdndFinished.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::{Event, xproto::*};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use yeet::model::ShelfModel;

x11rb::atom_manager! {
    Atoms: Cookie {
        XdndAware, XdndPosition, XdndStatus, XdndDrop, XdndLeave, XdndFinished,
        XdndActionCopy, XdndSelection, UTF8_STRING,
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn xdo(command: &str) -> String {
    let output = Command::new("timeout")
        .args(["30s", "xdotool"])
        .args(command.split_ascii_whitespace())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{command}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "waiting for {what}"
        );
        sleep(Duration::from_millis(40));
    }
}

const NOTE: &str = "Selected text\n\n明日の打ち合わせ – café 🍵";

fn app(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_yeet"));
    command
        .env_remove("WAYLAND_DISPLAY")
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_RUNTIME_DIR", home)
        .env("XDG_CURRENT_DESKTOP", "X11")
        .env("XDG_SESSION_TYPE", "x11")
        .env("YEET_BACKEND", "x11")
        .env("GSK_RENDERER", "cairo")
        .env("GSETTINGS_BACKEND", "memory")
        .env("GTK_A11Y", "none")
        .env("G_DEBUG", "fatal-criticals")
        .env("LANG", "C.UTF-8");
    command
}

struct Receiver {
    conn: RustConnection,
    atoms: Atoms,
    target: Window,
    width: u16,
    height: u16,
}

impl Receiver {
    fn new() -> Self {
        let (conn, screen) = x11rb::connect(None).unwrap();
        let screen = &conn.setup().roots[screen];
        let atoms = Atoms::new(&conn).unwrap().reply().unwrap();
        let target = conn.generate_id().unwrap();
        conn.create_window(
            screen.root_depth,
            target,
            screen.root,
            10,
            100,
            360,
            96,
            0,
            WindowClass::INPUT_OUTPUT,
            screen.root_visual,
            &CreateWindowAux::new(),
        )
        .unwrap()
        .check()
        .unwrap();

        let (width, height) = (screen.width_in_pixels, screen.height_in_pixels);
        conn.map_window(target).unwrap();
        conn.change_window_attributes(
            screen.root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
        )
        .unwrap()
        .check()
        .unwrap();
        Self {
            conn,
            atoms,
            target,
            width,
            height,
        }
    }

    // Focus and press Escape as soon as X maps the shelf. Polling for
    // the title with xdotool can skip the first frame of the reveal.
    fn first_shelf(&self) -> Window {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            while let Some(event) = self.conn.poll_for_event().unwrap() {
                if let Event::MapNotify(map) = event
                    && self
                        .conn
                        .get_property(false, map.window, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 16)
                        .unwrap()
                        .reply()
                        .is_ok_and(|name| name.value == b"Yeet")
                {
                    return map.window;
                }
            }
            sleep(Duration::from_millis(1));
        }
        panic!("waiting for the first shelf");
    }

    fn send(&self, source: Window, message: Atom, data: [u32; 5]) {
        let event = ClientMessageEvent::new(32, source, message, data);
        self.conn
            .send_event(false, source, EventMask::NO_EVENT, event)
            .unwrap();
        self.conn.flush().unwrap();
    }

    fn visible(&self, window: Window) -> bool {
        match self.conn.get_window_attributes(window).unwrap().reply() {
            Ok(attributes) => attributes.map_state == MapState::VIEWABLE,
            // Closing a preview destroys its window. Hiding the shelf
            // only unmaps it.
            Err(x11rb::errors::ReplyError::X11Error(error))
                if error.error_kind == x11rb::protocol::ErrorKind::Window =>
            {
                false
            }
            Err(error) => panic!("cannot inspect window {window}: {error}"),
        }
    }

    fn drag_from(&self, window: Window, version: u32) -> Window {
        self.drag_to_receiver(window, version, (128, 75), false)
            .unwrap()
    }

    fn drag_to_receiver(
        &self,
        window: Window,
        version: u32,
        (x, y): (i32, i32),
        cancel: bool,
    ) -> Option<Window> {
        let (conn, atoms, target) = (&self.conn, &self.atoms, self.target);
        conn.change_property32(
            PropMode::REPLACE,
            target,
            atoms.XdndAware,
            AtomEnum::ATOM,
            &[version],
        )
        .unwrap()
        .check()
        .unwrap();
        wait_for("shelf to open", || self.visible(window));
        xdo(&format!(
            "windowfocus --sync {window} sleep 0.4 mousemove --window {window} {x} {y}"
        ));
        xdo("sleep 0.1 mousedown 1 sleep 0.15");
        for x in [-30, -80, -50] {
            xdo(&format!("mousemove_relative -- {x} 0"));
            sleep(Duration::from_millis(90));
        }
        xdo("mousemove 180 150 sleep 0.2 mousemove 150 150");
        let mut released = false;
        let mut source = None;
        wait_for("drop or cancellation at the receiver", || {
            while let Some(event) = conn.poll_for_event().unwrap() {
                let Event::ClientMessage(event) = event else {
                    continue;
                };
                let sender = event.data.as_data32()[0];
                if event.type_ == atoms.XdndPosition {
                    self.send(
                        sender,
                        atoms.XdndStatus,
                        [target, 1, 0, 0, atoms.XdndActionCopy],
                    );
                    if !released {
                        if cancel {
                            xdo("sleep 0.1 key Escape sleep 0.2 mouseup 1");
                        } else {
                            xdo("sleep 0.1 mouseup 1");
                        }
                        released = true;
                    }
                } else if cancel && released && event.type_ == atoms.XdndLeave {
                    return true;
                } else if event.type_ == atoms.XdndDrop {
                    source = Some(sender);
                    return true;
                }
            }
            false
        });

        source
    }

    fn expect_selection(&self) {
        self.expect_text(self.atoms.UTF8_STRING, NOTE);
    }

    fn expect_text(&self, format: Atom, expected: &str) {
        let (conn, atoms, target) = (&self.conn, &self.atoms, self.target);
        conn.convert_selection(
            target,
            atoms.XdndSelection,
            format,
            atoms.XdndSelection,
            x11rb::CURRENT_TIME,
        )
        .unwrap();
        conn.flush().unwrap();
        wait_for("text", || {
            while let Some(event) = conn.poll_for_event().unwrap() {
                if let Event::SelectionNotify(reply) = event {
                    assert_ne!(reply.property, x11rb::NONE);
                    let data = conn
                        .get_property(true, target, reply.property, AtomEnum::ANY, 0, 1024)
                        .unwrap()
                        .reply()
                        .unwrap();
                    assert_eq!(String::from_utf8(data.value).unwrap(), expected);
                    return true;
                }
            }
            false
        });
    }

    fn finish(&self, source: Window, accepted: bool) {
        let action = if accepted {
            self.atoms.XdndActionCopy
        } else {
            0
        };
        self.send(
            source,
            self.atoms.XdndFinished,
            [self.target, accepted.into(), action, 0, 0],
        );
        wait_for("release of the drag selection", || {
            self.conn
                .get_selection_owner(self.atoms.XdndSelection)
                .unwrap()
                .reply()
                .unwrap()
                .owner
                == x11rb::NONE
        });
    }

    fn check_copy_feedback(&self, window: Window) {
        // Compare the same header during this run, independent of theme and
        // font. GTK can replay the last motion when showing the confirmation.
        let header = || {
            self.conn
                .get_image(ImageFormat::Z_PIXMAP, window, 80, 12, 170, 26, u32::MAX)
                .unwrap()
                .reply()
                .unwrap()
                .data
        };
        xdo(&format!(
            "windowfocus --sync {window} key Home mousemove --window {window} 120 22 sleep 0.3"
        ));
        let handle = header();
        let copied_at = Instant::now();
        xdo("key ctrl+c sleep 0.35");
        assert!(header() != handle, "the copy confirmation disappeared");
        xdo(&format!("mousemove --window {window} 145 22"));
        wait_for("drag count after pointer movement", || header() == handle);
        // A four-second timeout also restores the text without any motion.
        assert!(
            copied_at.elapsed() < Duration::from_secs(3),
            "the drag count did not return promptly on pointer motion"
        );
    }

    fn check_preview_text(&self, window: Window) {
        xdo(&format!(
            "windowfocus --sync {window} sleep 0.4 key Home space"
        ));
        let id = xdo("search --onlyvisible --sync --name ^Text");
        let preview: Window = id.trim().parse().unwrap();
        xdo(&format!(
            "windowmove {preview} 580 150 windowfocus --sync {preview} sleep 0.4"
        ));
        // Exercise the actual text view. Serializing a text buffer can
        // escape non-ASCII bytes or append a NUL on the way to a browser.
        for (keys, expected) in [("ctrl+Home shift+End", "Selected text"), ("ctrl+a", NOTE)] {
            xdo(&format!("key {keys} sleep 0.2"));
            if expected == NOTE {
                assert_eq!(self.drag_to_receiver(preview, 5, (68, 71), true), None);
                assert!(
                    self.visible(preview),
                    "Escape closed the preview during a drag"
                );
            }
            let source = self.drag_to_receiver(preview, 5, (68, 71), false).unwrap();
            for format in [
                "UTF8_STRING",
                "text/plain;charset=utf-8",
                "text/plain",
                "text/plain; charset=utf-8",
            ] {
                let atom = self
                    .conn
                    .intern_atom(false, format.as_bytes())
                    .unwrap()
                    .reply()
                    .unwrap()
                    .atom;
                self.expect_text(atom, expected);
            }
            self.finish(source, true);
            assert!(self.visible(preview));
        }
        xdo(&format!("windowfocus --sync {preview} key Escape"));
        wait_for("close text preview", || !self.visible(preview));
    }

    fn check_unused_reveal(&self, window: Window) {
        // A shelf with a note and a pin may have been put away on purpose.
        // An unrelated drag should only borrow it for the duration of the drag.
        xdo(&format!("windowfocus --sync {window} key Escape"));
        wait_for("populated shelf to hide", || !self.visible(window));
        for initial in [false, true] {
            if initial {
                self.open_at_edge(window);
            }
            self.conn
                .set_selection_owner(self.target, self.atoms.XdndSelection, x11rb::CURRENT_TIME)
                .unwrap()
                .check()
                .unwrap();
            wait_for("automatic reveal", || self.visible(window));
            sleep(Duration::from_millis(320));
            assert!(self.visible(window), "shelf disappeared during drag");
            self.conn
                .set_selection_owner(x11rb::NONE, self.atoms.XdndSelection, x11rb::CURRENT_TIME)
                .unwrap()
                .check()
                .unwrap();
            if initial {
                sleep(Duration::from_millis(700));
                assert!(self.visible(window), "a deliberate reveal was undone");
            } else {
                wait_for("unused populated shelf to hide", || !self.visible(window));
            }
        }
    }

    fn reopen(&self, window: Window) {
        xdo(&format!("windowfocus --sync {window} key Escape"));
        wait_for("shelf to hide", || !self.visible(window));
        self.open_at_edge(window);
    }

    fn open_at_edge(&self, window: Window) {
        // Xvfb doesn't have a window manager. Check the constraint
        // Mutter needs to keep the bottom of the strip below its panel
        // on later layouts, then actually use the last row of pixels.
        let strip = xdo("search --onlyvisible --name ^Yeet.edge$");
        let hints = x11rb::properties::WmSizeHints::get_normal_hints(
            &self.conn,
            strip.trim().parse().unwrap(),
        )
        .unwrap()
        .reply()
        .unwrap()
        .unwrap();
        assert_eq!(hints.min_size.map(|(_, h)| h), Some(i32::from(self.height)));
        xdo(&format!(
            "sleep 0.3 mousemove {} {} sleep 0.1 click 1",
            self.width - 1,
            self.height - 1
        ));
        wait_for("shelf to reopen at the edge", || self.visible(window));
    }
}

#[test]
#[ignore = "run by CI on a private Xvfb display with xdotool"]
fn retry_an_unacknowledged_drop() {
    assert_eq!(std::env::var("YEET_XVFB").as_deref(), Ok("1"));
    let receiver = Receiver::new();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let state = home.join("data/yeet/shelf.json");
    let mut shelf = ShelfModel::empty(state.clone());
    let other = home.join("unrelated.txt");
    fs::write(&other, "keep").unwrap();
    shelf.add_paths([other]).unwrap();
    shelf.toggle_pinned(0).unwrap();
    let remaining = fs::read(&state).unwrap();
    shelf.add_text(NOTE).unwrap();
    let original = fs::read(&state).unwrap();

    let _app = Running(app(home).spawn().unwrap());
    let window = receiver.first_shelf();

    receiver.check_unused_reveal(window);
    receiver.check_copy_feedback(window);
    assert_eq!(fs::read(&state).unwrap(), original);
    receiver.check_preview_text(window);
    assert_eq!(
        fs::read(&state).unwrap(),
        original,
        "a quotation consumed a row"
    );

    // Mutter reuses a single Xdnd proxy for different Wayland windows.
    // The same pointer at y=150 is now 140px into a taller receiver,
    // beyond the previous receiver's 96px input region.
    receiver
        .conn
        .configure_window(
            receiver.target,
            &ConfigureWindowAux::new().y(10).height(360),
        )
        .unwrap()
        .check()
        .unwrap();

    // Cancel over a destination that has already offered to accept the
    // text. Neither the handoff nor hiding the shelf should go through.
    assert_eq!(receiver.drag_to_receiver(window, 5, (128, 75), true), None);
    assert!(receiver.visible(window));
    assert_eq!(fs::read(&state).unwrap(), original);

    // Allow a slow target to read even after hiding the shelf. It never
    // acknowledges the transfer, so a new drag must still be possible.
    receiver.drag_from(window, 5);
    receiver.reopen(window);
    receiver.expect_selection();
    assert_eq!(fs::read(&state).unwrap(), original);

    let source = receiver.drag_from(window, 5);
    receiver.expect_selection();
    receiver.finish(source, false);
    receiver.reopen(window);
    assert_eq!(fs::read(&state).unwrap(), original, "rejected row was lost");

    // Xdnd v4 sends a zero success bit even for a successful transfer.
    for version in [5, 4] {
        let source = receiver.drag_from(window, version);
        receiver.expect_selection();
        receiver.finish(source, version == 5);
        wait_for("accepted row to leave the shelf", || {
            fs::read(&state).unwrap() == remaining
        });

        // Mutter can leave focus on Yeet after dropping into an editor.
        xdo("key BackSpace Delete sleep 0.25");
        assert_eq!(fs::read(&state).unwrap(), remaining);
        xdo("key ctrl+z");
        wait_for("undo after drop", || fs::read(&state).unwrap() == original);
    }

    // A successful send must also disarm the item itself if it was pinned.
    xdo(&format!("mousemove --window {window} 326 75 click 1"));
    wait_for("pinning the text", || {
        ShelfModel::load(state.clone()).unwrap().items()[0].pinned
    });
    let pinned = fs::read(&state).unwrap();
    let note_id = ShelfModel::load(state.clone()).unwrap().items()[0].id;
    let source = receiver.drag_from(window, 5);
    receiver.expect_selection();
    receiver.finish(source, true);
    xdo("key BackSpace Delete sleep 0.25");
    assert_eq!(fs::read(&state).unwrap(), pinned, "sent pin was lost");

    // With no selection left after the send, remove the second row by
    // its button. Undo must focus that row, even on a long shelf.
    xdo(&format!("mousemove --window {window} 365 127 click 1"));
    let only_note = || {
        let shelf = ShelfModel::load(state.clone()).unwrap();
        shelf.items().len() == 1 && shelf.items()[0].id == note_id
    };
    wait_for("removing the second pin", only_note);
    xdo("key ctrl+z");
    wait_for("restoring the second pin", || {
        fs::read(&state).unwrap() == pinned
    });
    xdo("key Delete");
    wait_for("Delete to remove the restored pin", only_note);

    // Point at the last pin before copying a file and text together.
    // Feedback appearing or clearing must not scroll another row under it.
    let files: Vec<_> = (0..12).map(|i| home.join(format!("report-{i}"))).collect();
    for path in &files {
        fs::write(path, "keep").unwrap();
    }
    assert!(app(home).args(&files).status().unwrap().success());
    wait_for("the note to move to the bottom", || {
        let shelf = ShelfModel::load(state.clone()).unwrap();
        shelf.items().len() == 13 && shelf.items()[12].id == note_id
    });
    xdo(&format!(
        "windowfocus --sync {window} sleep 0.5 key End sleep 0.4 \
         mousemove --window {window} 326 272 key shift+Up ctrl+c sleep 0.6 click 1"
    ));
    wait_for("unpinning the note during copy feedback", || {
        let shelf = ShelfModel::load(state.clone()).unwrap();
        !shelf.items().iter().any(|item| item.pinned)
    });

    // Change the selection and click again without moving the pointer.
    xdo("key End sleep 0.4 key shift+Up ctrl+c sleep 0.6 key End sleep 0.4 click 1");
    wait_for(
        "repinning the same note after changing the selection",
        || {
            let shelf = ShelfModel::load(state.clone()).unwrap();
            let rows = shelf.items();
            rows.len() == 13
                && rows[12].id == note_id
                && rows[12].pinned
                && rows[..12].iter().all(|item| !item.pinned)
        },
    );
    assert!(files.iter().all(|path| fs::read(path).unwrap() == b"keep"));
}
