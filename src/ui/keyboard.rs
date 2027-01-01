//! Shelf keyboard focus, row navigation and shortcut dispatch.
//! The preview and settings share shortcuts but own their focus.

use super::{Ui, scroll};
use gtk::{gdk, prelude::*};
use std::cell::Cell;
use std::rc::Rc;
use uuid::Uuid;
use yeet::model::ShelfItem;

pub(super) fn install(ui: &Rc<Ui>) {
    ui.track_shelf_focus();
    install_row_focus(&ui.list);
    install_navigation(ui);
    install_shortcuts(ui);
    {
        let weak = Rc::downgrade(ui);
        ui.next_pin.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                let index = next_pinned_index(ui.model.borrow().items(), ui.first_selected_index());
                if let Some(index) = index {
                    ui.focus_row(index, false);
                }
            }
        });
    }
}

pub(super) fn is_copy_shortcut(key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    keyboard_action(key, modifiers) == Some(KeyboardAction::Copy)
}

pub(super) fn close_on_escape(window: &gtk::Window) {
    let keys = gtk::EventControllerKey::new();
    let window_for_keys = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(window) = window_for_keys.upgrade() {
                window.close();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
}

impl Ui {
    fn track_shelf_focus(self: &Rc<Self>) {
        // On the first drop XWayland can give a row :focus-within
        // before the shelf has ever had keyboard focus.
        let weak = Rc::downgrade(self);
        self.shelf.connect_is_active_notify(move |shelf| {
            if shelf.is_active() {
                shelf.add_css_class("keyboard-active");
                // Never leave one revision on screen when another gets Ctrl+C.
                if let Some(ui) = weak.upgrade() {
                    ui.close_preview();
                }
            } else {
                shelf.remove_css_class("keyboard-active");
            }
        });
        // Closing a preview can uncover a row the pointer was resting
        // over. Only show its hint once the user moves the pointer again.
        let motion = &self.shelf_motion;
        let weak = Rc::downgrade(self);
        let position = Rc::new(Cell::new((0.0, 0.0)));
        let entered = position.clone();
        motion.connect_enter(move |_, x, y| entered.set((x, y)));
        motion.connect_motion(move |controller, x, y| {
            // GTK can synthesize motion on unmap. XWayland also reports
            // a fresh timestamp at the entry point, even when the last
            // actual movement took place in the preview.
            if controller.current_event_time() != gtk::gdk::CURRENT_TIME
                && position.replace((x, y)) != (x, y)
                && let Some(ui) = weak.upgrade()
            {
                ui.suppress_row_hints.set(false);
            }
        });
    }

    pub(super) fn focus_selection(&self) {
        if let Some(index) = self.first_selected_index() {
            self.focus_row_without_selection(index);
        } else if self.missing_notice.get_visible() && !self.model.borrow().is_empty() {
            // An external deletion is not a request to select a neighbour.
            // Copy, Delete and Space also act on a focused, unselected row,
            // so keep focus on the list until the user chooses another item.
            self.list.grab_focus();
        } else {
            self.focus_row(0, false);
        }
    }

    pub(super) fn first_selected_index(&self) -> Option<usize> {
        self.list
            .selected_rows()
            .into_iter()
            .map(|row| row.index() as usize)
            .min()
    }

    fn focused_row(&self) -> Option<gtk::ListBoxRow> {
        // GTK includes the widget itself when finding an ancestor.
        gtk::prelude::GtkWindowExt::focus(&self.shelf)?
            .ancestor(gtk::ListBoxRow::static_type())
            .and_downcast()
    }

    fn focused_row_index(&self) -> Option<usize> {
        usize::try_from(self.focused_row()?.index()).ok()
    }

    pub(super) fn focused_id(&self) -> Option<Uuid> {
        self.focused_row_index()
            .and_then(|index| self.model.borrow().items().get(index).map(|item| item.id))
    }

    pub(super) fn focus_row(&self, index: usize, extend_selection: bool) {
        let Some(row) = self.list.row_at_index(index as i32) else {
            if self.restore_original.is_visible() {
                self.restore_original.grab_focus();
            } else if self.restore_empty.is_visible() {
                self.restore_empty.grab_focus();
            } else if self.undo_button.is_child_visible() {
                self.undo_button.grab_focus();
            } else {
                self.list.grab_focus();
            }
            return;
        };
        if !extend_selection {
            self.list.unselect_all();
        }
        self.list.select_row(Some(&row));
        self.focus_list_row(&row);
    }

    pub(super) fn focus_row_without_selection(&self, index: usize) {
        if let Some(row) = self.list.row_at_index(index as i32) {
            self.focus_list_row(&row);
        } else {
            self.list.grab_focus();
        }
    }

    fn focus_list_row(&self, row: &gtk::ListBoxRow) {
        row.grab_focus();
        // Newly rebuilt rows can receive focus before they have coordinates.
        // Scroll after allocation so a pin or duplicate at the bottom of a
        // long shelf never leaves keyboard focus on an invisible row.
        if row.height() > 0 {
            return;
        }
        let Some(adjustment) = self.list.adjustment() else {
            return;
        };
        // Files can still own the keyboard after a drop. The shelf's
        // focus row must scroll into view even in an inactive window.
        scroll::reveal_after_layout(row, adjustment, |row, _| row.is_focus());
    }

    fn navigate_items(&self, navigation: Navigation, extend_selection: bool) {
        let item_count = self.model.borrow().items().len();
        let current = self
            .focused_row_index()
            .or_else(|| self.first_selected_index());
        if let Some(index) = navigation_target(current, item_count, navigation) {
            self.focus_row(index, extend_selection);
        }
    }

    fn preview_selected(self: &Rc<Self>) {
        if let Some(index) = self
            .focused_row_index()
            .or_else(|| self.first_selected_index())
        {
            self.preview_item(index);
        }
    }
}

fn next_pinned_index(items: &[ShelfItem], current: Option<usize>) -> Option<usize> {
    let start = current
        .map_or(0, |index| index.saturating_add(1))
        .min(items.len());
    (start..items.len())
        .chain(0..start)
        .find(|&i| items[i].pinned)
}

fn install_row_focus(list: &gtk::ListBox) {
    // GtkListBox keeps focus on a child button when the same row is
    // clicked again. Space over the name could then activate Remove.
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(|click, _, x, y| {
        if let Some(target) = click
            .widget()
            .and_then(|w| w.pick(x, y, gtk::PickFlags::DEFAULT))
            && target.ancestor(gtk::Button::static_type()).is_none()
            && let Some(row) = target.ancestor(gtk::ListBoxRow::static_type())
            && row.focus_child().is_some()
        {
            row.grab_focus();
        }
    });
    list.add_controller(click);

    // Ctrl+A can also originate on a footer button such as Clear.
    // Keep the current revision when returning focus to the list.
    list.connect_select_all(|list| {
        let row = list
            .focus_child()
            .and_downcast::<gtk::ListBoxRow>()
            .or_else(|| list.selected_rows().into_iter().next())
            .or_else(|| list.row_at_index(0));
        if let Some(row) = row {
            row.grab_focus();
        }
    });
}

// GtkListBox normally selects a row when Tab crosses a row boundary.
// Preserve the selection while visiting its controls in either direction.
// Leave popovers and the ends of the list to GTK.
fn tab_in_rows(ui: &Ui, focus: &gtk::Widget, backwards: bool) -> glib::Propagation {
    use gtk::DirectionType::{TabBackward, TabForward};
    let Some(row) = ui.focused_row() else {
        return glib::Propagation::Proceed;
    };
    if focus.has_css_class("row-action") {
        let direction = if backwards { TabBackward } else { TabForward };
        if row
            .child()
            .is_some_and(|content| content.child_focus(direction))
        {
            return glib::Propagation::Stop;
        }
        if backwards {
            return row.grab_focus().into();
        }
        if let Some(next) = ui.list.row_at_index(row.index() + 1) {
            return next.grab_focus().into();
        }
    } else if backwards
        && focus.is::<gtk::ListBoxRow>()
        && row.index() > 0
        && let Some(previous) = ui.list.row_at_index(row.index() - 1)
        && let Some(content) = previous.child()
    {
        return content.child_focus(TabBackward).into();
    }
    glib::Propagation::Proceed
}

fn install_navigation(ui: &Rc<Ui>) {
    let navigation = gtk::EventControllerKey::new();
    navigation.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(ui);
    navigation.connect_key_pressed(move |_, key, _, modifiers| {
        let Some(owner) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        // A stationary pointer over another row should not cover the
        // keyboard selection. Real pointer movement enables hints again.
        owner.suppress_row_hints.set(true);
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&owner.shelf) else {
            return glib::Propagation::Proceed;
        };
        if matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab) {
            let mods = modifiers.intersection(gtk::accelerator_get_default_mod_mask());
            if mods.is_empty() || mods == gdk::ModifierType::SHIFT_MASK {
                return tab_in_rows(&owner, &focus, !mods.is_empty());
            }
        }
        // GtkListBox can swallow the first arrow when only the list has
        // focus. It also only collapses a multi-selection when focus moves.
        // Home on the first row would leave Delete armed for every row.
        if !modifiers.contains(gdk::ModifierType::SHIFT_MASK)
            && let Some(KeyboardAction::Navigate(target)) = keyboard_action(key, modifiers)
            && (focus.is::<gtk::ListBoxRow>() || focus.is::<gtk::ListBox>())
        {
            owner.navigate_items(target, false);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    ui.list.add_controller(navigation);
}

fn install_shortcuts(ui: &Rc<Ui>) {
    let keys = gtk::EventControllerKey::new();
    // The focused row is unmapped until the first frame of the slide.
    // GTK stops propagation there, so catch early shortcuts on the way
    // down. Once mapped, give buttons and menus first use of the keys.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let mapped = keys.clone();
    ui.list
        .connect_map(move |_| mapped.set_propagation_phase(gtk::PropagationPhase::Bubble));
    let unmapped = keys.clone();
    ui.list
        .connect_unmap(move |_| unmapped.set_propagation_phase(gtk::PropagationPhase::Capture));
    let weak = Rc::downgrade(ui);
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        let Some(ui) = weak.upgrade().filter(|ui| ui.shelf_shown.get()) else {
            return glib::Propagation::Proceed;
        };
        let Some(action) = keyboard_action(key, modifiers) else {
            return glib::Propagation::Proceed;
        };
        match action {
            // On XWayland Escape can arrive here before the compositor
            // cancels the drag. Leave the shelf ready for another attempt.
            KeyboardAction::Hide if ui.drag_active.get() => {
                #[cfg(not(target_os = "windows"))]
                if let Some(drag) = ui.current_drag.upgrade() {
                    super::drag_source::cancel_drag(&drag);
                }
            }
            KeyboardAction::Hide => ui.hide(),
            KeyboardAction::Remove => ui.remove_selected(),
            KeyboardAction::Restore => ui.restore_last(),
            KeyboardAction::Preview => ui.preview_selected(),
            KeyboardAction::Copy => ui.copy_selected(),
            KeyboardAction::Paste => ui.capture_clipboard(),
            KeyboardAction::SelectAll => ui.list.emit_select_all(),
            KeyboardAction::Navigate(navigation) => ui.navigate_items(
                navigation,
                modifiers.contains(gdk::ModifierType::SHIFT_MASK),
            ),
        }
        glib::Propagation::Stop
    });
    ui.shelf.add_controller(keys);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Navigation {
    Previous,
    Next,
    First,
    Last,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KeyboardAction {
    Hide,
    Remove,
    Restore,
    Preview,
    Copy,
    Paste,
    SelectAll,
    Navigate(Navigation),
}

fn keyboard_action(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<KeyboardAction> {
    // Wayland may still include a pointer button after dropping in a
    // different client. Only keyboard modifiers affect shelf shortcuts.
    if modifiers.intersects(
        gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::META_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::HYPER_MASK,
    ) {
        return None;
    }
    if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
        return match key {
            gdk::Key::z | gdk::Key::Z if !modifiers.contains(gdk::ModifierType::SHIFT_MASK) => {
                Some(KeyboardAction::Restore)
            }
            gdk::Key::a | gdk::Key::A => Some(KeyboardAction::SelectAll),
            gdk::Key::c | gdk::Key::C => Some(KeyboardAction::Copy),
            gdk::Key::v | gdk::Key::V if !modifiers.contains(gdk::ModifierType::SHIFT_MASK) => {
                Some(KeyboardAction::Paste)
            }
            _ => None,
        };
    }
    match key {
        gdk::Key::Escape => Some(KeyboardAction::Hide),
        gdk::Key::Delete | gdk::Key::KP_Delete | gdk::Key::BackSpace => {
            Some(KeyboardAction::Remove)
        }
        gdk::Key::space | gdk::Key::Return | gdk::Key::KP_Enter => Some(KeyboardAction::Preview),
        gdk::Key::Up | gdk::Key::KP_Up => Some(KeyboardAction::Navigate(Navigation::Previous)),
        gdk::Key::Down | gdk::Key::KP_Down => Some(KeyboardAction::Navigate(Navigation::Next)),
        gdk::Key::Home | gdk::Key::KP_Home => Some(KeyboardAction::Navigate(Navigation::First)),
        gdk::Key::End | gdk::Key::KP_End => Some(KeyboardAction::Navigate(Navigation::Last)),
        _ => None,
    }
}

fn navigation_target(
    current: Option<usize>,
    item_count: usize,
    navigation: Navigation,
) -> Option<usize> {
    if item_count == 0 {
        return None;
    }
    let last = item_count - 1;
    Some(match navigation {
        Navigation::Previous => current.unwrap_or(0).min(last).saturating_sub(1),
        Navigation::Next => current.map_or(0, |index| index.saturating_add(1).min(last)),
        Navigation::First => 0,
        Navigation::Last => last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_shortcuts_cover_all_shelf_operations() {
        let none = gdk::ModifierType::empty();
        let control = gdk::ModifierType::CONTROL_MASK;

        assert_eq!(
            keyboard_action(gdk::Key::Down, none),
            Some(KeyboardAction::Navigate(Navigation::Next))
        );
        assert_eq!(
            keyboard_action(gdk::Key::Up, none),
            Some(KeyboardAction::Navigate(Navigation::Previous))
        );
        assert_eq!(
            keyboard_action(gdk::Key::Delete, none),
            Some(KeyboardAction::Remove)
        );
        assert_eq!(
            keyboard_action(gdk::Key::c, control),
            Some(KeyboardAction::Copy)
        );
        assert_eq!(
            keyboard_action(gdk::Key::v, control),
            Some(KeyboardAction::Paste)
        );
        assert_eq!(
            keyboard_action(gdk::Key::V, control),
            Some(KeyboardAction::Paste)
        );
        assert_eq!(keyboard_action(gdk::Key::v, none), None);
        assert_eq!(
            keyboard_action(gdk::Key::v, control | gdk::ModifierType::SHIFT_MASK),
            None
        );
        assert_eq!(
            keyboard_action(gdk::Key::v, control | gdk::ModifierType::ALT_MASK),
            None
        );
        assert_eq!(
            keyboard_action(gdk::Key::z, control),
            Some(KeyboardAction::Restore)
        );
        assert_eq!(keyboard_action(gdk::Key::z, none), None);
        assert_eq!(
            keyboard_action(gdk::Key::z, control | gdk::ModifierType::BUTTON1_MASK),
            Some(KeyboardAction::Restore)
        );
        assert_eq!(
            keyboard_action(gdk::Key::z, control | gdk::ModifierType::ALT_MASK),
            None
        );
        assert_eq!(
            keyboard_action(gdk::Key::z, control | gdk::ModifierType::SHIFT_MASK),
            None
        );
        assert_eq!(
            keyboard_action(gdk::Key::space, none),
            Some(KeyboardAction::Preview)
        );
        assert_eq!(
            keyboard_action(gdk::Key::Escape, none),
            Some(KeyboardAction::Hide)
        );
        assert_eq!(
            keyboard_action(gdk::Key::a, control),
            Some(KeyboardAction::SelectAll)
        );
    }

    #[test]
    fn pin_navigation_wraps_without_reordering_the_shelf() {
        let mut items: Vec<ShelfItem> = (0..205)
            .map(|idx| serde_json::from_value(serde_json::json!({"path":idx.to_string()})).unwrap())
            .collect();
        assert_eq!(next_pinned_index(&[], None), None);
        assert_eq!(next_pinned_index(&items, Some(0)), None);
        items[202].pinned = true;
        assert_eq!(next_pinned_index(&items, Some(202)), Some(202));
        items[204].pinned = true;
        for (current, expected) in [
            (None, 202),
            (Some(0), 202),
            (Some(202), 204),
            (Some(203), 204),
            (Some(204), 202),
            (Some(usize::MAX), 202),
        ] {
            assert_eq!(next_pinned_index(&items, current), Some(expected));
        }
    }

    #[test]
    fn navigation_stops_at_boundaries_and_handles_an_empty_shelf() {
        assert_eq!(navigation_target(None, 0, Navigation::Next), None);
        assert_eq!(navigation_target(None, 3, Navigation::Next), Some(0));
        assert_eq!(navigation_target(Some(0), 3, Navigation::Previous), Some(0));
        assert_eq!(navigation_target(Some(0), 3, Navigation::Last), Some(2));
        assert_eq!(navigation_target(Some(2), 3, Navigation::Next), Some(2));
        assert_eq!(navigation_target(Some(2), 3, Navigation::First), Some(0));
    }
}
