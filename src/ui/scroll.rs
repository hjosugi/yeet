//! Keep the active row visible across navigation and list layout changes.

use gtk::prelude::*;
use std::cell::Cell;
use std::ops::RangeInclusive;
use std::rc::Rc;

/// The location of a row acted on directly, independent of the selection.
/// In particular Ctrl+A can include hundreds of rows above the pointer.
#[derive(Clone, Copy)]
pub(super) struct Position {
    index: i32,
    offset: f64,
}

impl Position {
    pub(super) fn capture(list: &gtk::ListBox, index: usize) -> Option<Self> {
        let index = i32::try_from(index).ok()?;
        let adjustment = list.adjustment()?;
        let bounds = list.row_at_index(index)?.allocation();
        let offset = f64::from(bounds.y()) - adjustment.value();
        (offset < adjustment.page_size() && offset + f64::from(bounds.height()) > 0.)
            .then_some(Self { index, offset })
    }

    pub(super) fn restore(self, list: &gtk::ListBox) -> bool {
        let Some(adjustment) = list.adjustment() else {
            return false;
        };
        let Some(row) = list
            .row_at_index(self.index)
            .or_else(|| list.row_at_index(self.index - 1))
            .filter(|row| row.is_selected())
        else {
            return false;
        };
        row.grab_focus();
        row.add_tick_callback(move |row, _| {
            if !row.is_focus() {
                return glib::ControlFlow::Break;
            }
            if row.height() == 0 {
                return glib::ControlFlow::Continue;
            }
            align(row, &adjustment, self.offset);
            glib::ControlFlow::Break
        });
        true
    }
}

fn align(row: &impl IsA<gtk::Widget>, adjustment: &gtk::Adjustment, offset: f64) {
    let bounds = row.allocation();
    let max_offset = (adjustment.page_size() - f64::from(bounds.height())).max(0.);
    adjustment.set_value(f64::from(bounds.y()) - offset.clamp(0., max_offset));
}

// The rows already have their new heights by the time GTK emits "changed".
// Remember which ones were on screen, including after a manual scroll.
fn visible_rows(list: &gtk::ListBox, adjustment: &gtk::Adjustment) -> Option<RangeInclusive<i32>> {
    let top = adjustment.value();
    let bottom = top + adjustment.page_size();
    let first = list.row_at_y(top as i32)?.index();
    let last = list
        .row_at_y((bottom - 1.) as i32)
        .map_or(i32::MAX, |row| row.index());
    Some(first..=last)
}

pub(super) fn install(list: &gtk::ListBox, adjustment: &gtk::Adjustment) {
    list.set_adjustment(Some(adjustment));
    let visible = Rc::new(Cell::new(None));
    // GTK can clamp the value to a smaller page *before* "changed",
    // while row_at_y still uses the old allocations. That isn't a user
    // scroll and must not replace our last known visible rows.
    let bounds = |a: &gtk::Adjustment| (a.upper(), a.page_size());
    let layout = Rc::new(Cell::new(bounds(adjustment)));
    let last_layout = layout.clone();
    let last = visible.clone();
    let weak = list.downgrade();
    adjustment.connect_value_changed(move |adjustment| {
        if last_layout.get() == bounds(adjustment)
            && let Some(list) = weak.upgrade()
        {
            last.set(visible_rows(&list, adjustment));
        }
    });
    let weak = list.downgrade();
    adjustment.connect_changed(move |adjustment| {
        let (upper, page) = layout.replace(bounds(adjustment));
        if let Some(list) = weak.upgrade()
            && let Some(previous) = visible.replace(visible_rows(&list, adjustment))
            // Dismissing a notice gives the same rows more space. GTK
            // already clamps the end. Scrolling a previously clipped
            // neighbour into view can move Pin or Remove under a click.
            && (adjustment.upper() != upper || adjustment.page_size() < page)
        {
            keep_row_visible(&list, adjustment, previous);
        }
    });

    // GTK moves focus by whole rows but scrolls by a fraction of the page.
    // Keep GTK's range selection and align the focused row after the move.
    list.connect_move_cursor(|list, step, _, _, _| {
        if step != gtk::MovementStep::Pages {
            return;
        }
        let (Some(adjustment), Some(start)) = (list.adjustment(), list.focus_child()) else {
            return;
        };
        let offset = f64::from(start.allocation().y()) - adjustment.value();
        list.add_tick_callback(move |list, _| {
            if let Some(row) = list.focus_child() {
                align(&row, &adjustment, offset);
            }
            glib::ControlFlow::Break
        });
    });
}

// Larger text can move every row. A notice can also shrink the page
// after End, Shift+Up, Ctrl+C. Keep the selection together if it fits,
// giving priority to the row that would open on Space.
fn keep_row_visible(
    list: &gtk::ListBox,
    adjustment: &gtk::Adjustment,
    previous: RangeInclusive<i32>,
) {
    let value = adjustment.value();
    let page = adjustment.page_size();
    let focus = list.focus_child().and_downcast::<gtk::ListBoxRow>();
    // The user scrolled away deliberately. Ctrl+A doesn't make the
    // partially visible row at the bottom the new focus.
    if focus
        .as_ref()
        .is_some_and(|row| !previous.contains(&row.index()))
    {
        return;
    }
    let focused = focus.as_ref().map(|row| row.allocation());
    let clipped = list.selected_rows().into_iter().chain(focus).filter(|row| {
        let bounds = row.allocation();
        let top = f64::from(bounds.y());
        let bottom = f64::from(bounds.y() + bounds.height());
        previous.contains(&row.index())
            && (top < value || bottom > value + page)
            && focused.is_none_or(|active| {
                let start = top.min(f64::from(active.y()));
                let end = bottom.max(f64::from(active.y() + active.height()));
                end - start <= page || bounds.y() == active.y()
            })
    });
    if let Some(row) = clipped.max_by_key(gtk::ListBoxRow::index) {
        reveal_after_layout(&row, adjustment.clone(), move |_, adjustment| {
            adjustment.value() == value
        });
    }
}

// Changing the offset during allocation can update the adjustment while
// leaving the viewport at its old position. Check for intervening keyboard
// or pointer input before scrolling on the next frame.
pub(super) fn reveal_after_layout(
    row: &gtk::ListBoxRow,
    adjustment: gtk::Adjustment,
    still_needed: impl Fn(&gtk::ListBoxRow, &gtk::Adjustment) -> bool + 'static,
) {
    row.add_tick_callback(move |row, _| {
        if row.height() == 0 {
            return glib::ControlFlow::Continue;
        }
        if still_needed(row, &adjustment) {
            let (top, bottom) = reveal_bounds(row, adjustment.page_size());
            adjustment.clamp_page(top, bottom);
        }
        glib::ControlFlow::Break
    });
}

// After Undo GTK knows the new rows' coordinates only on the next frame.
// Revealing just the first selected row can leave the rest of the drag
// offscreen. Keep focus as the anchor for selections taller than the page.
fn reveal_bounds(row: &gtk::ListBoxRow, page: f64) -> (f64, f64) {
    let edges = |row: &gtk::ListBoxRow| {
        let bounds = row.allocation();
        (
            f64::from(bounds.y()),
            f64::from(bounds.y() + bounds.height()),
        )
    };
    let focus = edges(row);
    if row.is_focus()
        && row.is_selected()
        && let Some(list) = row.parent().and_downcast::<gtk::ListBox>()
    {
        let mut range = focus;
        for selected in list.selected_rows() {
            let (top, bottom) = edges(&selected);
            range = (range.0.min(top), range.1.max(bottom));
            if range.1 - range.0 > page {
                return focus;
            }
        }
        return range;
    }
    focus
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "run by CI on a private Xvfb display"]
fn resizing_rows_keeps_the_visible_focus_but_respects_manual_scrolling() {
    use std::time::Duration;

    fn settle() {
        let loop_ = glib::MainLoop::new(None, false);
        let quit = loop_.clone();
        glib::timeout_add_local_once(Duration::from_millis(250), move || quit.quit());
        loop_.run();
    }

    assert_eq!(std::env::var("YEET_XVFB").as_deref(), Ok("1"));
    gtk::init().unwrap();
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Multiple);
    let viewport = gtk::Viewport::builder()
        .scroll_to_focus(false)
        .child(&list)
        .build();
    let scroll = gtk::ScrolledWindow::builder().child(&viewport).build();
    let adjustment = scroll.vadjustment();
    install(&list, &adjustment);
    let window = gtk::Window::builder()
        .default_width(400)
        .default_height(280)
        .child(&scroll)
        .build();
    for _ in 0..206 {
        list.append(&gtk::ListBoxRow::new());
    }
    // Model a text-size change without touching global desktop settings.
    let resize = |height| {
        for index in 0..206 {
            list.row_at_index(index).unwrap().set_height_request(height);
        }
        settle();
    };
    window.present();
    resize(52);
    let visible = |row: &gtk::ListBoxRow| {
        let bounds = row.allocation();
        let start = adjustment.value();
        start <= f64::from(bounds.y())
            && f64::from(bounds.y() + bounds.height()) <= start + adjustment.page_size()
    };
    // Test the middle too. At the very end GTK can mask a missing
    // correction by clamping the scroll offset when the rows shrink.
    for index in [52, 203] {
        let row = list.row_at_index(index).unwrap();
        list.unselect_all();
        list.select_row(Some(&row));
        row.grab_focus();
        settle();
        assert!(visible(&row));
        for height in [99, 52] {
            resize(height);
            assert!(visible(&row), "row {index} disappeared at height {height}");
            assert!(row.is_focus() && row.is_selected());
        }
    }
    // Making room for a larger toolbar can first make wrapped rows
    // shorter, then taller as the new font reaches them. GTK can clamp
    // the old scroll value before announcing the new page dimensions.
    resize(57);
    list.row_at_index(205).unwrap().grab_focus();
    let active = list.row_at_index(202).unwrap();
    active.grab_focus();
    list.select_all();
    settle();
    for height in [52, 99, 88, 57, 52] {
        resize(height);
        assert!(
            visible(&active),
            "all selected, lost row at height {height}"
        );
    }
    adjustment.set_value(0.);
    settle();
    resize(99);
    assert_eq!(adjustment.value(), 0.);
    let row = list.row_at_index(203).unwrap();
    assert!(row.is_selected() && !visible(&row));

    // A notice disappears while the user is pointing at the second
    // selected row. Don't scroll to the clipped top of the first one.
    let target = list.row_at_index(1).unwrap();
    target.grab_focus();
    adjustment.set_value(14.);
    settle();
    assert!(visible(&target));
    let page = adjustment.page_size();
    window.set_default_height(320);
    settle();
    assert!(adjustment.page_size() > page);
    assert_eq!(adjustment.value(), 14.);
    // Focus a short restored selection at the bottom of a long list.
    // Also check disjoint ranges and a selection too large for one page.
    let last = list.row_at_index(205).unwrap();
    let first = list.row_at_index(203).unwrap();
    list.unselect_all();
    list.select_row(Some(&first));
    list.select_row(Some(&last));
    first.grab_focus();
    reveal_after_layout(&first, adjustment.clone(), |row, _| row.is_focus());
    settle();
    assert!(visible(&first) && visible(&last));
    list.select_all();
    adjustment.set_value(0.);
    reveal_after_layout(&first, adjustment.clone(), |row, _| row.is_focus());
    settle();
    assert!(visible(&first));
    window.close();
}
