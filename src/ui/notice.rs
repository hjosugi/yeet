//! Short-lived messages share the footer with the temporary-shelf reminder.

use super::Ui;
use gtk::prelude::*;
use std::rc::Rc;
use std::time::Duration;
use yeet::i18n::tr;

pub(super) struct TimedNotice {
    timer: Option<glib::SourceId>,
    before: i32,
    minimum_before_edit: i32,
    copy_result: bool,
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
    }

    pub(super) fn before_row_edit(&self) {
        // A row edit doesn't change a successful copy. Let the user click
        // Pin or Remove twice, but clear a failed edit on a successful retry.
        let keep = self.shelf_motion.contains_pointer()
            && self
                .timed_notice
                .borrow()
                .as_ref()
                .is_some_and(|n| n.copy_result);
        if !keep {
            self.reset_notice();
            return;
        }
        // A shorter heading or count after an edit can lower the minimum.
        let minimum = self.minimum_shelf_height();
        if let Some(n) = self.timed_notice.borrow_mut().as_mut() {
            n.minimum_before_edit = n.minimum_before_edit.max(minimum);
        }
    }

    fn minimum_shelf_height(&self) -> i32 {
        self.shelf
            .measure(gtk::Orientation::Vertical, self.shelf.default_width())
            .0
    }

    pub(super) fn reset_notice(&self) {
        let notice = self.timed_notice.take();
        if let Some(n) = notice {
            if let Some(timer) = n.timer {
                timer.remove();
            }
            // GTK keeps the minimum height forced by a wrapped message.
            // Give it back unless the user independently enlarged the shelf.
            let height = self.shelf.default_height();
            if height > n.before && height <= self.minimum_shelf_height().max(n.minimum_before_edit)
            {
                self.shelf.set_default_height(n.before);
            }
        }
        let temporary = self.model.borrow().is_temporary();
        self.notice.set_visible(temporary);
        if temporary {
            self.notice.set_text(tr("temporary_shelf"));
        }
    }

    pub(super) fn show_notice(self: &Rc<Self>, message: &str) {
        self.start_notice(message, false);
    }

    pub(super) fn show_copy_result(self: &Rc<Self>, message: &str) {
        self.start_notice(message, true);
    }

    fn start_notice(self: &Rc<Self>, message: &str, copy_result: bool) {
        if !self.shelf_shown.get() {
            return;
        }
        self.reset_notice();
        let before = self.shelf.default_height();
        self.notice.set_text(message);
        self.notice.set_visible(true);
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(Duration::from_secs(4), move || {
            if let Some(ui) = weak.upgrade() {
                if let Some(n) = ui.timed_notice.borrow_mut().as_mut() {
                    n.timer.take();
                }
                // Recentering a shorter shelf or revealing more of a list
                // scrolled to the end can put another row under the pointer.
                if !ui.shelf_motion.contains_pointer() {
                    ui.reset_notice();
                }
            }
        });
        self.timed_notice.replace(Some(TimedNotice {
            timer: Some(timer),
            before,
            minimum_before_edit: 0,
            copy_result,
        }));
    }
}
