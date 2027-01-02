//! Files can accept a drop before opening the paths, or ask about conflicts
//! later. Removing a row must not invalidate the handoff. The same grace
//! period lets the user recover a mistakenly removed batch without a dialog.

use super::{Ui, scroll::Position, set_button_accessibility};
use gtk::prelude::{ButtonExt, WidgetExt};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::{RemovedItems, ShelfItem};

const RESTORE_WINDOW: Duration = Duration::from_secs(5 * 60);
// Some mail clients don't read an attachment until the first save or send.
// Bound retention even when the tray process runs for days.
const TRANSFER_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) struct Removal {
    id: Uuid,
    items: RemovedItems,
    selection: HashSet<Uuid>,
    position: Option<Position>,
    state: RemovalState,
}

#[derive(PartialEq)]
pub(super) enum RemovalState {
    Undoable,
    OriginalMissing,
    WaitingForRetry(usize),
}

impl Removal {
    pub(super) fn waiting_items(&self) -> impl Iterator<Item = &ShelfItem> {
        self.items
            .items()
            .filter(|_| self.state != RemovalState::Undoable)
    }

    fn summary(&self) -> String {
        let mut items = self.items.items();
        let Some(first) = items.next() else {
            return String::new();
        };
        let mut text = first.display_name();
        if !first.managed
            && let Some(parent) = first.path.parent().and_then(Path::file_name)
        {
            text = format!("{} · {text}", parent.to_string_lossy());
        }
        if items.len() > 0 {
            text.push_str(&format!(" (+{})", items.len()));
        }
        if let RemovalState::WaitingForRetry(restored) = self.state
            && restored > 0
        {
            let counts = tr("restore_summary")
                .replace("{restored}", &restored.to_string())
                .replace(
                    "{total}",
                    &(restored + self.items.items().len()).to_string(),
                );
            text = format!("{counts} · {text}");
        }
        text
    }

    fn hint(&self) -> &'static str {
        if self
            .items
            .items()
            .any(|i| i.path.exists() && !i.is_available())
        {
            tr("different_file")
        } else if matches!(self.state, RemovalState::WaitingForRetry(_)) {
            tr("restore_missing")
        } else {
            tr("missing_hint")
        }
    }
}

// A failed retry must neither consume its entry nor permanently block
// older undo actions. Give it priority again once the original is back.
fn next_removal(removals: &[Removal]) -> Option<usize> {
    removals
        .iter()
        .rposition(|entry| {
            !matches!(entry.state, RemovalState::WaitingForRetry(_))
                || entry.items.items().any(ShelfItem::is_available)
        })
        .or_else(|| removals.len().checked_sub(1))
}

#[test]
fn a_missing_original_can_be_retried_without_blocking_the_previous_undo() {
    use std::fs;
    use yeet::model::ShelfModel;

    let dir = tempfile::tempdir().unwrap();
    let mut model = ShelfModel::in_memory();
    let mut history = Vec::new();
    for name in ["first", "second"] {
        let path = dir.path().join(name);
        fs::write(&path, name).unwrap();
        model.add_paths([path]).unwrap();
        history.push(Removal {
            id: Uuid::new_v4(),
            items: model.detach(|_| true).unwrap(),
            selection: HashSet::new(),
            position: None,
            state: RemovalState::Undoable,
        });
    }
    let second = dir.path().join("second");
    let away = dir.path().join("moved");
    fs::rename(&second, &away).unwrap();
    assert_eq!(next_removal(&history), Some(1));
    history[1].state = RemovalState::WaitingForRetry(0);
    assert_eq!(next_removal(&history), Some(0));
    fs::rename(away, second).unwrap();
    assert_eq!(next_removal(&history), Some(1));
    assert_eq!(next_removal(&[]), None);
}

impl Ui {
    // Undo also holds a snapshot of the selection. Keep both snapshots
    // pointed at the same originals after merging a temporary shelf.
    pub(super) fn remap_shelf_selections(&self, replacements: &HashMap<Uuid, Uuid>) {
        if replacements.is_empty() {
            return;
        }
        let remap = |ids: &mut HashSet<Uuid>| {
            *ids = ids
                .iter()
                .map(|id| *replacements.get(id).unwrap_or(id))
                .collect();
        };
        remap(&mut self.selected.borrow_mut());
        for entry in self.removals.borrow_mut().iter_mut() {
            remap(&mut entry.selection);
        }
    }

    pub(super) fn finish_drop(self: &Rc<Self>, ids: &HashSet<Uuid>) {
        if let Some(batch) = self.model.borrow_mut().hold_transfers(ids) {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(TRANSFER_WINDOW, move || {
                if let Some(ui) = weak.upgrade() {
                    ui.model.borrow_mut().release_transfers(Some(batch));
                }
            });
        }
        let removal = self.detach(|item| !item.pinned && ids.contains(&item.id));
        // A drop can leave the keyboard on Yeet while the user continues
        // typing in the destination. Disarm sent pins as well as removed
        // items, without clearing a newer selection made during the transfer.
        self.selected.borrow_mut().retain(|id| !ids.contains(id));
        self.rebuild_rows();
        if self.shelf_shown.get() {
            if let Some(index) = self.first_selected_index() {
                self.focus_row_without_selection(index);
            } else {
                self.list.grab_focus();
            }
        }
        if let Err(error) = removal {
            // The receiver already has the payload. Retrying the drag
            // would send it twice. Only the shelf edit needs a retry.
            self.report_write_error("sent_removal_failed", error);
        } else {
            self.hide_after_removal();
        }
    }

    pub(super) fn detach(
        self: &Rc<Self>,
        matches: impl Fn(&ShelfItem) -> bool,
    ) -> std::io::Result<Option<Position>> {
        let removed = self.model.borrow_mut().detach(matches)?;
        if removed.is_empty() {
            return Ok(None);
        }
        Ok(self.remember_removal(removed, RemovalState::Undoable))
    }

    pub(super) fn remember_removal(
        self: &Rc<Self>,
        items: RemovedItems,
        state: RemovalState,
    ) -> Option<Position> {
        let id = Uuid::new_v4();
        // Clearing or dragging the entire shelf can affect many more items
        // than the user had selected. Undo must not arm them all for dragging.
        let selection = self.selected.borrow().clone();
        let position = items
            .single_index()
            .and_then(|index| Position::capture(&self.list, index));
        self.removals.borrow_mut().push(Removal {
            id,
            items,
            selection,
            position,
            state,
        });
        self.update_recovery();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(RESTORE_WINDOW, move || {
            if let Some(ui) = weak.upgrade() {
                ui.expire_removal(id);
            }
        });
        position
    }

    fn expire_removal(self: &Rc<Self>, id: Uuid) {
        let mut removals = self.removals.borrow_mut();
        let Some(index) = removals.iter().position(|entry| entry.id == id) else {
            return;
        };
        let entry = removals.remove(index);
        drop(removals);
        self.model.borrow_mut().discard(entry.items);
        self.update_recovery();
        if entry.state != RemovalState::Undoable {
            self.originals
                .borrow_mut()
                .sync(self, self.model.borrow().items());
            if self.removals.borrow().is_empty() {
                self.hide_if_empty();
            }
        }
    }

    pub(super) fn forget_readded(&self, added: &[Uuid]) {
        if added.is_empty() || self.removals.borrow().is_empty() {
            return;
        }
        let ids: HashSet<_> = added.iter().collect();
        let model = self.model.borrow();
        let paths: HashSet<_> = model
            .items()
            .iter()
            .filter(|item| !item.managed && ids.contains(&item.id))
            .map(|item| item.path.as_path())
            .collect();
        if !paths.is_empty() {
            self.removals.borrow_mut().retain_mut(|entry| {
                if entry.state != RemovalState::Undoable {
                    entry.items.forget_readded(&paths);
                }
                !entry.items.is_empty()
            });
            self.update_recovery();
        }
    }

    pub(super) fn update_recovery(&self) {
        let removals = self.removals.borrow();
        let next = next_removal(&removals).map(|index| &removals[index]);

        if let Some(next) = next {
            let summary = next.summary();
            let label = format!("{}\n{summary}\n{}", tr("restore_items"), tr("undo_session"));
            self.undo_button.set_tooltip_text(Some(&label));
            // The central button already shows the shortcut and deadline.
            self.restore_empty.set_tooltip_text(Some(&summary));
            for button in [&self.undo_button, &self.restore_empty] {
                set_button_accessibility(button, &label, "Ctrl+Z");
            }
        }
        let missing = removals
            .last()
            .filter(|entry| entry.state != RemovalState::Undoable);
        let older = next
            .zip(missing)
            .is_some_and(|(next, shown)| next.id != shown.id);
        self.undo_button
            .set_label(tr(if older { "undo_previous" } else { "undo" }));
        let ready = missing.is_some_and(|entry| entry.items.items().any(ShelfItem::is_available));
        let in_center = next.is_some() && missing.is_none() && self.model.borrow().is_empty();
        // On a temporary shelf the retention notice can take three lines
        // at large text sizes. Give the time-limited action the entire
        // placeholder until the drop instructions are useful again.
        if self.restore_empty.get_visible() != in_center {
            self.restore_empty.set_visible(in_center);
            self.empty.set_visible(!in_center);
            self.update_edge_hints();
        }
        let show_undo = next.is_some() && !ready && !in_center;
        self.undo_slot
            .set_visible_child_name(if show_undo { "undo" } else { "empty" });
        self.missing_notice.set_visible(missing.is_some());
        self.missing_hint.set_visible(!ready);
        self.restore_original.set_visible(ready);
        if let Some(entry) = missing {
            let name = entry.summary();
            self.missing_name.set_text(&name);
            let paths = entry
                .items
                .items()
                .take(5)
                .map(|item| item.path.display().to_string())
                .collect::<Vec<_>>()
                .join("\n");
            self.missing_notice.set_tooltip_text(Some(&paths));
            self.missing_hint.set_text(entry.hint());
        }
    }

    pub(super) fn discard_removals(&self) {
        for entry in self.removals.borrow_mut().drain(..) {
            self.model.borrow_mut().discard(entry.items);
        }
        self.model.borrow_mut().end_session();
        self.update_recovery();
    }

    pub(super) fn restore_last(self: &Rc<Self>) {
        self.cancel_pending_hide();
        let Some(index) = next_removal(&self.removals.borrow()) else {
            return;
        };
        let mut entry = self.removals.borrow_mut().remove(index);
        let deduplicate = self.settings.borrow().deduplicate_items;
        let result = self
            .model
            .borrow_mut()
            .restore(&mut entry.items, deduplicate);
        let ids = match result {
            Ok(ids) => ids,
            Err(error) => {
                self.removals.borrow_mut().insert(index, entry);
                self.report_write_error("undo_failed", error);
                return;
            }
        };
        if let Some(first) = ids.first() {
            // A successful drag leaves the list unselected. Undoing a later
            // removal by button should reveal that item, even far down the list.
            let mut selected = self.selected.borrow_mut();
            selected.clone_from(&entry.selection);
            if !self
                .model
                .borrow()
                .items()
                .iter()
                .any(|item| selected.contains(&item.id))
            {
                selected.clear();
                selected.insert(*first);
            }
        }
        let position = entry.position;
        if !entry.items.is_empty() {
            let previous = match entry.state {
                RemovalState::WaitingForRetry(count) => count,
                _ => 0,
            };
            entry.state = RemovalState::WaitingForRetry(previous + ids.len());
            self.removals.borrow_mut().insert(index, entry);
        }
        self.update_recovery();
        if ids.is_empty() {
            self.originals
                .borrow_mut()
                .sync(self, self.model.borrow().items());
        } else {
            self.refresh_at(position);
        }
    }

    pub(super) fn cancel_pending_hide(&self) {
        if let Some(timer) = self.pending_hide.take() {
            timer.remove();
        }
    }

    // Files can ask about conflicts after it has accepted a drop. Leave a
    // moment to notice Undo without taking focus back from the recipient.
    pub(super) fn hide_after_removal(self: &Rc<Self>) {
        self.cancel_pending_hide();
        if !self.shelf_shown.get()
            || !self.settings.borrow().auto_hide
            || !self.model.borrow().is_empty()
        {
            return;
        }
        let weak = Rc::downgrade(self);
        let mut extended = false;
        let timer = glib::timeout_add_local(Duration::from_secs(5), move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            // Allow time to read Undo and finish a click. XWayland can keep
            // reporting a hover after the pointer has left for a Wayland
            // window, so an idle hover gets only one extra interval.
            let flags = ui.restore_empty.state_flags();
            if ui.restore_empty.is_visible()
                && (flags.contains(gtk::StateFlags::ACTIVE)
                    || (!extended && flags.contains(gtk::StateFlags::PRELIGHT)))
            {
                extended = true;
                return glib::ControlFlow::Continue;
            }
            ui.pending_hide.take();
            ui.hide_if_empty();
            glib::ControlFlow::Break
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
        self.remove_ids(&ids);
    }

    pub(super) fn remove_item(self: &Rc<Self>, id: Uuid) {
        self.remove_ids(&HashSet::from([id]));
    }

    fn remove_ids(self: &Rc<Self>, ids: &HashSet<Uuid>) {
        let Some(index) = self
            .model
            .borrow()
            .items()
            .iter()
            .position(|i| ids.contains(&i.id))
        else {
            return;
        };
        let position = match self.detach(|item| ids.contains(&item.id)) {
            Ok(position) => position,
            Err(error) => return self.report_write_error("remove_failed", error),
        };
        // The context menu, row button and Delete key should leave the
        // same neighbour selected, even at the end of a long shelf.
        {
            let mut selected = self.selected.borrow_mut();
            selected.retain(|id| !ids.contains(id));
            let model = self.model.borrow();
            if selected.is_empty()
                && let Some(next) = model.items().get(index).or_else(|| model.items().last())
            {
                selected.insert(next.id);
            }
        }
        self.refresh_at(position);
        self.hide_after_removal();
    }

    pub(super) fn clear_unpinned(self: &Rc<Self>) {
        if let Err(error) = self.detach(|item| !item.pinned) {
            return self.report_write_error("remove_failed", error);
        }
        self.selected.borrow_mut().clear();
        self.refresh();
        self.hide_after_removal();
    }
}
