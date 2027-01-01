//! Copy feedback reuses the header. Longer notices share the footer
//! with the temporary-shelf reminder.

use super::Ui;
use gtk::prelude::*;
use std::rc::Rc;
use std::time::Duration;
use yeet::i18n::tr;

pub(super) struct TimedNotice {
    timer: Option<glib::SourceId>,
    location: Location,
}

#[derive(Clone, Copy)]
enum Location {
    Header,
    Footer { previous_height: i32 },
}

impl Ui {
    pub(super) fn track_notice_expiry(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.shelf_motion.connect_leave(move |_| {
            if let Some(ui) = weak.upgrade() {
                let expired = ui
                    .timed_notice
                    .borrow()
                    .as_ref()
                    .is_some_and(|n| n.timer.is_none());
                if expired {
                    ui.reset_notice();
                }
            }
        });
        // Show what a drag here would send as soon as the user aims at it.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |motion, _, _| {
            // GTK replays the last pointer position when the overlay is
            // drawn, even after a jump to a native Wayland window. Only
            // real movement should restore the drag label.
            if motion.current_event_time() != gtk::gdk::CURRENT_TIME
                && let Some(ui) = weak.upgrade()
                && ui.copy_result.is_visible()
            {
                ui.reset_notice();
            }
        });
        self.drag_all.add_controller(motion);
    }

    pub(super) fn reset_notice(&self) {
        let notice = self.timed_notice.take();
        if let Some(n) = notice {
            if let Some(timer) = n.timer {
                timer.remove();
            }
            match n.location {
                Location::Header => {
                    self.copy_result.set_visible(false);
                    self.drag_all.set_opacity(1.0);
                }
                Location::Footer { previous_height } => {
                    // Return the space required by a wrapped message unless
                    // the user independently enlarged the shelf.
                    let height = self.shelf.default_height();
                    let (minimum, ..) = self
                        .shelf
                        .measure(gtk::Orientation::Vertical, self.shelf.default_width());
                    if height > previous_height && height <= minimum {
                        self.shelf.set_default_height(previous_height);
                    }
                }
            }
        }
        let temporary = self.model.borrow().is_temporary();
        self.notice.set_visible(temporary);
        if temporary {
            self.notice.set_text(tr("temporary_shelf"));
        }
    }

    pub(super) fn show_notice(self: &Rc<Self>, message: &str) {
        if !self.shelf_shown.get() {
            return;
        }
        self.reset_notice();
        let previous_height = self.shelf.default_height();
        self.notice.set_text(message);
        self.notice.set_visible(true);
        self.schedule_expiry(Location::Footer { previous_height });
    }

    pub(super) fn show_copy_result(self: &Rc<Self>, message: &str) {
        if !self.shelf_shown.get() {
            return;
        }
        self.reset_notice();
        self.copy_result.set_text(message);
        self.drag_all.set_opacity(0.0);
        self.copy_result.set_visible(true);
        self.schedule_expiry(Location::Header);
    }

    fn schedule_expiry(self: &Rc<Self>, location: Location) {
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(Duration::from_secs(4), move || {
            if let Some(ui) = weak.upgrade() {
                if let Some(n) = ui.timed_notice.borrow_mut().as_mut() {
                    n.timer.take();
                }
                // Recentering a shorter shelf or revealing more of a list
                // scrolled to the end can put another row under the pointer.
                if matches!(location, Location::Header) || !ui.shelf_motion.contains_pointer() {
                    ui.reset_notice();
                }
            }
        });
        self.timed_notice.replace(Some(TimedNotice {
            timer: Some(timer),
            location,
        }));
    }
}
