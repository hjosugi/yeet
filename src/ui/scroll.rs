//! Keep the active row visible across navigation and list layout changes.

use gtk::prelude::*;
use std::cell::Cell;
use std::ops::RangeInclusive;
use std::rc::Rc;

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
    let last = visible.clone();
    let weak = list.downgrade();
    adjustment.connect_value_changed(move |adjustment| {
        if let Some(list) = weak.upgrade() {
            last.set(visible_rows(&list, adjustment));
        }
    });
    let weak = list.downgrade();
    adjustment.connect_changed(move |adjustment| {
        if let Some(list) = weak.upgrade()
            && let Some(previous) = visible.replace(visible_rows(&list, adjustment))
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
                let bounds = row.allocation();
                let max_offset = (adjustment.page_size() - f64::from(bounds.height())).max(0.);
                adjustment.set_value(f64::from(bounds.y()) - offset.clamp(0., max_offset));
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
    let focus = list
        .focus_child()
        .and_downcast::<gtk::ListBoxRow>()
        .filter(|row| previous.contains(&row.index()));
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
            let bounds = row.allocation();
            adjustment.clamp_page(
                f64::from(bounds.y()),
                f64::from(bounds.y() + bounds.height()),
            );
        }
        glib::ControlFlow::Break
    });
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
    adjustment.set_value(0.);
    settle();
    resize(99);
    assert_eq!(adjustment.value(), 0.);
    let row = list.row_at_index(203).unwrap();
    assert!(row.is_selected() && !visible(&row));
    window.close();
}
