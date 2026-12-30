//! Files can accept a drop before opening the paths, or ask about conflicts
//! later. Removing a row must not invalidate the handoff. The same grace
//! period lets the user recover a mistakenly removed batch without a dialog.

use super::Ui;
use gtk::prelude::WidgetExt;
use std::rc::Rc;
use std::time::Duration;
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::ShelfItem;

const RESTORE_WINDOW: Duration = Duration::from_secs(5 * 60);

impl Ui {
    pub(super) fn detach(self: &Rc<Self>, matches: impl Fn(&ShelfItem) -> bool) {
        let removed = match self.model.borrow_mut().detach(matches) {
            Ok(removed) if !removed.is_empty() => removed,
            Ok(_) => return,
            Err(error) => {
                eprintln!("yeet: {error:#}");
                return;
            }
        };
        let id = Uuid::new_v4();
        self.removals.borrow_mut().push((id, removed));
        self.update_recovery();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(RESTORE_WINDOW, move || {
            if let Some(ui) = weak.upgrade() {
                ui.expire_removal(id);
            }
        });
    }

    fn expire_removal(&self, id: Uuid) {
        let mut removals = self.removals.borrow_mut();
        if let Some(index) = removals.iter().position(|(key, _)| *key == id) {
            let (_, removed) = removals.remove(index);
            self.model.borrow().discard(removed);
        }
        drop(removals);
        self.update_recovery();
    }

    pub(super) fn update_recovery(&self) {
        let available = !self.removals.borrow().is_empty();
        self.undo_button.set_visible(available);
        let mut hint = tr("drop_here").to_owned();
        if available {
            hint.push_str("\n\n");
            hint.push_str(tr("restore_items"));
        }
        self.empty.set_text(&hint);
    }

    pub(super) fn discard_removals(&self) {
        for (_, removed) in self.removals.borrow_mut().drain(..) {
            self.model.borrow().discard(removed);
        }
        self.undo_button.set_visible(false);
    }

    pub(super) fn restore_last(self: &Rc<Self>) {
        self.cancel_pending_hide();
        let Some((id, mut removed)) = self.removals.borrow_mut().pop() else {
            return;
        };
        let deduplicate = self.settings.borrow().deduplicate_items;
        let result = self.model.borrow_mut().restore(&mut removed, deduplicate);
        let missing = !removed.is_empty();
        if missing {
            self.removals.borrow_mut().push((id, removed));
        }
        self.update_recovery();
        match result {
            Ok(ids) => {
                if !ids.is_empty() {
                    *self.selected.borrow_mut() = ids.into_iter().collect();
                    self.refresh();
                }
                if missing {
                    self.show_message(tr("missing_file"), tr("restore_missing"));
                }
            }
            Err(error) => {
                eprintln!("yeet: {error:#}");
            }
        }
    }

    pub(super) fn cancel_pending_hide(&self) {
        if let Some(timer) = self.pending_hide.take() {
            timer.remove();
        }
    }

    // After an explicit Delete or Clear, keep Ctrl+Z routed to the shelf
    // briefly. Accepted drops still return focus to the recipient at once.
    fn hide_after_manual_removal(self: &Rc<Self>) {
        self.cancel_pending_hide();
        if !self.shelf_shown.get()
            || !self.settings.borrow().auto_hide
            || !self.model.borrow().is_empty()
        {
            return;
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(Duration::from_secs(5), move || {
            if let Some(ui) = weak.upgrade() {
                ui.pending_hide.take();
                ui.hide_if_empty();
            }
        });
        self.pending_hide.set(Some(timer));
    }

    pub(super) fn remove_selected(self: &Rc<Self>) {
        let mut ids = self.selected.borrow().clone();
        if ids.is_empty()
            && let Some(id) = self.focused_id()
        {
            ids.insert(id);
        }
        let next_focus = self.first_selected_index().unwrap_or(0);
        self.detach(|item| ids.contains(&item.id));
        self.selected.borrow_mut().clear();
        self.refresh();
        let remaining = self.model.borrow().items().len();
        self.focus_row(next_focus.min(remaining.saturating_sub(1)), false);
        self.hide_after_manual_removal();
    }

    pub(super) fn clear_unpinned(self: &Rc<Self>) {
        self.detach(|item| !item.pinned);
        self.selected.borrow_mut().clear();
        self.refresh();
        self.hide_after_manual_removal();
    }

    pub(super) fn remove_item(self: &Rc<Self>, id: Uuid) {
        self.detach(|item| item.id == id);
        self.selected.borrow_mut().remove(&id);
        self.refresh();
        self.hide_after_manual_removal();
    }
}
