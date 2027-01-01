//! Keep the user's chosen position separate from where the window fits today.

use super::{SHELF_HEIGHT, Ui};
use crate::platform;
use gtk::gdk;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use yeet::i18n::tr;
use yeet::settings::{SHELF_WIDTH, ScreenEdge};

pub(super) fn transition(edge: ScreenEdge) -> gtk::RevealerTransitionType {
    match edge {
        ScreenEdge::Left => gtk::RevealerTransitionType::SlideRight,
        ScreenEdge::Right => gtk::RevealerTransitionType::SlideLeft,
    }
}

pub(super) struct ShelfMove {
    start: (i32, i32),
    timer: glib::SourceId,
}

impl Ui {
    pub(super) fn track_shelf_moves(self: &Rc<Self>) {
        // Observe presses without claiming a gesture. GtkWindowHandle owns
        // the move and the window manager can swallow the release, even
        // on Escape. A second gesture would miss the next press.
        let press = gtk::EventControllerLegacy::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        press.connect_event(move |_, event| {
            let primary = event.event_type() == gdk::EventType::ButtonPress
                && event
                    .downcast_ref::<gdk::ButtonEvent>()
                    .is_some_and(|button| button.button() == gdk::BUTTON_PRIMARY);
            if (primary || event.event_type() == gdk::EventType::TouchBegin)
                && let Some(ui) = weak.upgrade()
            {
                ui.begin_shelf_move();
            }
            glib::Propagation::Proceed
        });
        self.move_handle.add_controller(press);

        // This controller belongs to the grip only. Arrows in the list
        // navigate rows, and arrows in the preview navigate pictures.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            if state.intersects(gtk::accelerator_get_default_mod_mask()) {
                return glib::Propagation::Proceed;
            }
            let step = 16;
            let (dx, dy) = match key {
                gdk::Key::Left => (-step, 0),
                gdk::Key::Right => (step, 0),
                gdk::Key::Up => (0, -step),
                gdk::Key::Down => (0, step),
                _ => return glib::Propagation::Proceed,
            };
            if let Some(ui) = weak.upgrade()
                && !ui.drag_active.get()
                && let Some(point) = platform::shifted_shelf_position(&ui.shelf, dx, dy)
            {
                let edge = ui.settings.borrow().edge;
                if ui.save_placement(edge, Some(point)) {
                    platform::update_shelf_placement(&ui.shelf, edge);
                } else {
                    ui.show_notice(tr("position_save_failed"));
                }
            }
            glib::Propagation::Stop
        });
        self.move_handle.add_controller(keys);
    }

    fn begin_shelf_move(self: &Rc<Self>) {
        // Another press can arrive before the previous release was polled.
        if let Some(start) = self.stop_tracking_move() {
            self.save_move(start);
        }
        let Some(start) = platform::current_shelf_position(&self.shelf) else {
            return;
        };
        // The window manager owns the move and can consume the release.
        // Poll only after a grip press, never on map or monitor changes.
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local(Duration::from_millis(120), move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let held = platform::shelf_grip_held();
            if held == Some(true) {
                return glib::ControlFlow::Continue;
            }
            ui.shelf_move.take();
            if held == Some(false) {
                ui.save_move(start);
            }
            glib::ControlFlow::Break
        });
        self.shelf_move.set(Some(ShelfMove { start, timer }));
    }

    pub(super) fn finish_shelf_move(self: &Rc<Self>) {
        // Hiding the shelf mid-drag cancels the move. Hiding it just
        // after release still needs to commit the final position.
        if let Some(start) = self.stop_tracking_move()
            && platform::shelf_grip_held() == Some(false)
        {
            self.save_move(start);
        }
    }

    fn stop_tracking_move(&self) -> Option<(i32, i32)> {
        let pending = self.shelf_move.take()?;
        pending.timer.remove();
        Some(pending.start)
    }

    fn save_move(self: &Rc<Self>, start: (i32, i32)) {
        let Some((x, y)) = platform::current_shelf_position(&self.shelf) else {
            return;
        };
        // A click on a clamped shelf is not a request to anchor it there.
        if (x, y) == start || self.settings.borrow().shelf_position == Some([x, y]) {
            return;
        }
        let edge = self.settings.borrow().edge;
        if !self.save_placement(edge, Some([x, y])) {
            self.show_notice(tr("position_save_failed"));
        }
    }

    // Keep the next reveal and the next launch in sync, including when
    // the settings directory is read-only.
    fn save_placement(&self, edge: ScreenEdge, position: Option<[i32; 2]>) -> bool {
        let mut settings = self.settings.borrow().clone();
        settings.edge = edge;
        settings.shelf_position = position;
        if let Err(error) = settings.save() {
            eprintln!("yeet: settings: {error}");
            return false;
        }
        *self.settings.borrow_mut() = settings;
        platform::set_manual_shelf_position(position.map(|[x, y]| (x, y)));
        platform::set_reveal_monitor(None);
        self.update_edge_hints();
        true
    }

    pub(super) fn change_shelf_edge(self: &Rc<Self>, edge: ScreenEdge) -> bool {
        // Choosing another edge also clears any manual placement.
        self.stop_tracking_move();
        if !self.save_placement(edge, None) {
            return false;
        }
        self.revealer.set_transition_type(transition(edge));
        platform::update_shelf_placement(&self.shelf, edge);
        self.rebuild_edges(&self.app);
        true
    }
}

// GTK grows the window to fit large text and retains that allocation as
// the default. During a scale transition the minimum size can change over
// several frames, especially while relaying out hundreds of rows.
pub(super) fn follow_text_scale(shelf: &gtk::ApplicationWindow) {
    let settings = shelf.settings();
    let dpi = Cell::new(settings.gtk_xft_dpi());
    let original = Rc::new(Cell::new(None));
    let pending = Rc::new(Cell::new(None::<gtk::TickCallbackId>));
    let weak = shelf.downgrade();
    settings.connect_gtk_xft_dpi_notify(move |settings| {
        let Some(shelf) = weak.upgrade() else { return };
        let current = settings.gtk_xft_dpi();
        let previous = dpi.replace(current);
        if current == previous {
            return;
        }
        if let Some(callback) = pending.take() {
            callback.remove();
        }
        if current > previous {
            if original.get().is_none() {
                original.set(Some((previous, shelf.default_size())));
            }
            return;
        }

        let (initial, (width, height)) = original
            .get()
            .unwrap_or((current, (SHELF_WIDTH, SHELF_HEIGHT)));
        let saved = original.clone();
        let callback = pending.clone();
        let transition = ScaleTransition::default();
        let id = shelf.add_tick_callback(move |shelf, clock| {
            let w = shelf.measure(gtk::Orientation::Horizontal, -1).0;
            let h = shelf.measure(gtk::Orientation::Vertical, w.max(width)).0;
            if !transition.ready(clock.frame_time(), (w, h), (width, height)) {
                return glib::ControlFlow::Continue;
            }

            callback.take();
            if current <= initial {
                saved.take();
            }
            let (now_w, now_h) = shelf.default_size();
            if now_w > width || now_h > height {
                shelf.set_default_size(width.min(now_w), height.min(now_h));
            }
            glib::ControlFlow::Break
        });
        pending.set(Some(id));
    });
}

#[derive(Default)]
struct ScaleTransition {
    started: Cell<Option<i64>>,
    minimum: Cell<Option<(i32, i32)>>,
    changed: Cell<i64>,
}

impl ScaleTransition {
    // Frame times are in microseconds. A partial zoom out may still need
    // more room. Wait for the minimum to settle, but stop even if content
    // changes continuously. There is no frame callback between changes.
    fn ready(&self, now: i64, minimum: (i32, i32), target: (i32, i32)) -> bool {
        if minimum.0 <= target.0 && minimum.1 <= target.1 {
            return true;
        }
        let first = self.started.get().unwrap_or(now);
        self.started.set(Some(first));
        if self.minimum.replace(Some(minimum)) != Some(minimum) {
            self.changed.set(now);
        }
        now - self.changed.get() >= 180_000 || now - first >= 1_000_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinking_a_large_shelf_waits_past_intermediate_widths() {
        let transition = ScaleTransition::default();
        let target = (400, 360);
        for (ms, width) in [(50, 476), (100, 476), (200, 433), (260, 407)] {
            assert!(!transition.ready(ms * 1_000, (width, 360), target));
        }
        assert!(!transition.ready(310_000, (383, 378), target));
        assert!(transition.ready(330_000, (383, 360), target));
    }

    #[test]
    fn partial_zoom_and_changing_contents_both_stop_requesting_frames() {
        let target = (400, 360);
        let stable = ScaleTransition::default();
        assert!(!stable.ready(100_000, (510, 360), target));
        assert!(stable.ready(280_000, (510, 360), target));
        let changing = ScaleTransition::default();
        for i in 0..10 {
            assert!(!changing.ready(i * 100_000, (500 + i as i32, 360), target));
        }
        assert!(changing.ready(1_000_000, (525, 360), target));
    }
}
