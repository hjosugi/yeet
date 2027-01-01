//! Keep image navigation, shelf focus and clipboard feedback together.

use super::{image_page, is_image};
use crate::ui::{Ui, drag_source, keyboard, rows, set_button_accessibility, show_message};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::ShelfItem;

enum Selection {
    Passage(gtk::TextView),
    Address(gtk::Label),
}

// The preview owns its current revision. Never infer it from the shelf's
// selection, which can change while the window is open.
struct Preview {
    ui: Weak<Ui>,
    opened: RefCell<ShelfItem>,
    content: gtk::Box,
    status: gtk::Stack,
    hint: gtk::Label,
    confirmation: gtk::Label,
    reset: Cell<Option<glib::SourceId>>,
    previous: gtk::Button,
    next: gtk::Button,
}

impl Preview {
    fn new(ui: Weak<Ui>, opened: ShelfItem) -> Rc<Self> {
        Rc::new(Self {
            ui,
            opened: RefCell::new(opened),
            content: gtk::Box::new(gtk::Orientation::Vertical, 0),
            status: gtk::Stack::new(),
            hint: gtk::Label::new(None),
            confirmation: gtk::Label::new(None),
            reset: Cell::new(None),
            previous: gtk::Button::from_icon_name("go-previous-symbolic"),
            next: gtk::Button::from_icon_name("go-next-symbolic"),
        })
    }

    fn track_passage(self: &Rc<Self>, view: &gtk::TextView) {
        let weak = Rc::downgrade(self);
        // A selection can change without toggling has-selection. Never
        // leave "Selection copied" underneath an uncopied extension.
        view.buffer().connect_mark_set(move |buffer, _, mark| {
            if (mark == &buffer.get_insert() || mark == &buffer.selection_bound())
                && let Some(preview) = weak.upgrade()
            {
                preview.show_hint();
            }
        });
    }

    fn selection(&self) -> Option<Selection> {
        let focus = self.content.root()?.focus()?;
        if let Some(view) = focus.downcast_ref::<gtk::TextView>() {
            // During mark-set the marks already moved, but GTK may still
            // report the previous value of the has-selection property.
            return view
                .buffer()
                .selection_bounds()
                .map(|_| Selection::Passage(view.clone()));
        }
        let address = focus.downcast::<gtk::Label>().ok()?;
        address.selection_bounds()?;
        Some(Selection::Address(address))
    }

    fn cancel_reset(&self) {
        if let Some(timer) = self.reset.take() {
            timer.remove();
        }
    }

    fn show_hint(&self) {
        self.cancel_reset();
        let item = self.opened.borrow();
        let key = if matches!(self.selection(), Some(Selection::Passage(_))) {
            "preview_selection_hint"
        } else if !item.managed {
            "preview_path_hint"
        } else if drag_source::offers_text(&item) {
            "preview_text_hint"
        } else if item.source_uri.is_some() {
            "preview_source_hint"
        } else {
            "preview_image_hint"
        };
        self.hint.set_text(tr(key));
        self.status.set_visible_child(&self.hint);
    }

    fn copied(self: &Rc<Self>, message: &str) {
        self.cancel_reset();
        self.confirmation.set_text(message);
        self.status.set_visible_child(&self.confirmation);
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            if let Some(preview) = weak.upgrade() {
                preview.reset.take();
                preview.show_hint();
            }
        });
        self.reset.set(Some(timer));
    }

    fn copy(self: &Rc<Self>, window: &gtk::Window) {
        if let Some(selection) = self.selection() {
            match selection {
                Selection::Passage(view) => view.emit_copy_clipboard(),
                Selection::Address(label) => label.emit_copy_clipboard(),
            }
            self.copied(tr("selection_copied"));
            return;
        }
        let opened = self.opened.borrow();
        // Follow a rename by ID, even when several rows have the same name.
        let current = self.ui.upgrade().and_then(|ui| {
            ui.model
                .borrow()
                .items()
                .iter()
                .find(|item| item.id == opened.id)
                .cloned()
        });
        let item = current.as_ref().unwrap_or(&opened);
        if !item.is_available() {
            show_message(window, tr("missing_file"), &item.display_name());
        } else if let Some(message) = drag_source::copy_items(&[item], &window.clipboard()) {
            self.copied(message);
        } else {
            show_message(window, tr("copy_failed"), &item.display_name());
        }
    }

    fn with_source(self: &Rc<Self>, image: &gtk::Picture, source: String) -> gtk::Widget {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        image.set_vexpand(true);
        content.append(image);
        let attribution = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        attribution.set_margin_start(8);
        attribution.set_margin_end(8);
        attribution.set_margin_bottom(8);
        let address = gtk::Label::new(Some(&source));
        address.add_css_class("preview-source");
        address.set_hexpand(true);
        address.set_selectable(true);
        super::elide_with_tooltip(&address);
        attribution.append(&address);
        let copy = gtk::Button::with_label(tr("copy_source"));
        let weak = Rc::downgrade(self);
        copy.connect_clicked(move |button| {
            button.clipboard().set_text(&source);
            if let Some(preview) = weak.upgrade() {
                preview.copied(tr("source_copied"));
            }
        });
        attribution.append(&copy);
        content.append(&attribution);
        content.upcast()
    }

    fn show_page(self: &Rc<Self>, page: gtk::Widget, items: &[ShelfItem]) {
        let page = if let Some(image) = page.downcast_ref::<gtk::Picture>()
            && let Some(source) = self.opened.borrow().source_uri.clone()
        {
            self.with_source(image, source)
        } else {
            page
        };
        let old = self.content.first_child();
        page.set_vexpand(true);
        self.content.append(&page);
        if let Some(old) = old {
            // GTK can keep dispatching keys to the old widget until
            // the next frame. Transfer focus before detaching it, but
            // leave an active navigation button alone.
            if old.is_focus() || old.focus_child().is_some() {
                page.child_focus(gtk::DirectionType::TabForward);
            }
            self.content.remove(&old);
        }
        self.show_hint();
        let opened = self.opened.borrow();
        let (prev, next) = image_neighbours(items, opened.id);
        for (button, target) in [(&self.previous, prev), (&self.next, next)] {
            button.set_visible(prev.is_some() || next.is_some());
            button.set_sensitive(target.is_some());
        }
    }

    fn step(self: &Rc<Self>, window: &gtk::Window, forward: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let model = ui.model.borrow();
        let items = model.items();
        let (prev, next) = image_neighbours(items, self.opened.borrow().id);
        let Some(index) = (if forward { next } else { prev }) else {
            return;
        };
        let item = &items[index];
        if !item.is_available() {
            show_message(window, tr("missing_file"), &item.display_name());
            return;
        }
        let title = rows::preview_title(items, index);
        let page = image_page(window, item, &title);
        self.opened.replace(item.clone());
        self.show_page(page, items);
        // At the end of a sequence the focused arrow is disabled.
        // Repeated Enter must not start moving in the opposite direction.
        if gtk::prelude::GtkWindowExt::focus(window).is_none() {
            self.content.child_focus(gtk::DirectionType::TabForward);
        }
        let selected = ui.selected.borrow().contains(&item.id);
        drop(model);
        if selected {
            ui.focus_row_without_selection(index);
        } else {
            ui.focus_row(index, false);
        }
    }
}

fn image_neighbours(items: &[ShelfItem], id: Uuid) -> (Option<usize>, Option<usize>) {
    let Some(current) = items
        .iter()
        .position(|item| item.id == id && is_image(&item.path))
    else {
        return (None, None);
    };
    let is_picture = |&i: &usize| is_image(&items[i].path);
    (
        (0..current).rev().find(is_picture),
        (current + 1..items.len()).find(is_picture),
    )
}

pub(super) fn present(
    window: &gtk::Window,
    ui: &Rc<Ui>,
    opened: ShelfItem,
    page: gtk::Widget,
    truncated: bool,
) {
    // A revision number at the end of a long title matters at large
    // text sizes. Keep the system title intact for the window switcher.
    #[cfg(target_os = "linux")]
    {
        let bar = gtk::HeaderBar::new();
        let title = gtk::Label::new(None);
        title.add_css_class("title");
        super::elide_with_tooltip(&title);
        title.set_single_line_mode(true);
        window
            .bind_property("title", &title, "label")
            .sync_create()
            .build();
        bar.set_title_widget(Some(&title));
        window.set_titlebar(Some(&bar));
    }
    window.set_accessible_role(gtk::AccessibleRole::Dialog);
    let announce_title = |window: &gtk::Window| {
        window.update_property(&[gtk::accessible::Property::Label(
            window.title().as_deref().unwrap_or_else(|| tr("preview")),
        )]);
    };
    announce_title(window);
    window.connect_title_notify(announce_title);
    window.update_property(&[
        gtk::accessible::Property::Description(tr("preview_help")),
        gtk::accessible::Property::KeyShortcuts("Escape Ctrl+C"),
    ]);
    keyboard::close_on_escape(window);
    ui.preview_window.set(Some(window));
    let owner = Rc::downgrade(ui);
    window.connect_close_request(move |_| {
        if let Some(ui) = owner.upgrade() {
            ui.preview_window.set(None);
            ui.suppress_row_hints.set(true);
        }
        glib::Propagation::Proceed
    });
    let preview = Preview::new(Rc::downgrade(ui), opened);
    let footer = preview.footer(window);
    let layout = gtk::Box::new(gtk::Orientation::Vertical, 0);
    layout.append(&preview.content);
    if truncated {
        // Keep this outside the text buffer. Select All must copy only
        // the displayed excerpt, with no explanation appended.
        let more = gtk::Label::new(Some(tr("preview_read_more")));
        more.set_wrap(true);
        more.set_justify(gtk::Justification::Center);
        more.set_margin_start(8);
        more.set_margin_end(8);
        layout.append(&more);
    }
    layout.append(&footer);
    if let Some(view) = page
        .downcast_ref::<gtk::ScrolledWindow>()
        .and_then(|scroll| scroll.child())
        .and_downcast::<gtk::TextView>()
    {
        preview.track_passage(&view);
    }
    preview.show_page(page, ui.model.borrow().items());
    window.set_child(Some(&layout));

    preview.connect_keys(window);
    window.present();
}

impl Preview {
    fn footer(self: &Rc<Self>, window: &gtk::Window) -> gtk::Box {
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        footer.set_margin_start(8);
        footer.set_margin_end(8);
        footer.set_margin_top(8);
        footer.set_margin_bottom(8);
        // The hint may wrap onto two lines at large text sizes. A
        // homogeneous stack keeps the picture and both arrows still
        // during the shorter confirmation and when the hint returns.
        self.status.set_hexpand(true);
        for label in [&self.hint, &self.confirmation] {
            label.set_wrap(true);
            label.set_justify(gtk::Justification::Center);
            label.set_accessible_role(gtk::AccessibleRole::Status);
            self.status.add_child(label);
        }
        footer.append(&self.previous);
        footer.append(&self.status);
        footer.append(&self.next);
        for (button, forward, label, key) in [
            (&self.previous, false, tr("previous_image"), "Left"),
            (&self.next, true, tr("next_image"), "Right"),
        ] {
            button.set_valign(gtk::Align::Center);
            button.set_tooltip_text(Some(label));
            set_button_accessibility(button, label, key);
            let weak = Rc::downgrade(self);
            let window = window.downgrade();
            button.connect_clicked(move |_| {
                if let (Some(preview), Some(window)) = (weak.upgrade(), window.upgrade()) {
                    preview.step(&window, forward);
                }
            });
        }
        footer
    }

    fn connect_keys(self: &Rc<Self>, window: &gtk::Window) {
        let preview = self.clone();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |controller, key, _, modifiers| {
            let Some(window) = controller.widget().and_downcast::<gtk::Window>() else {
                return glib::Propagation::Proceed;
            };
            if keyboard::is_copy_shortcut(key, modifiers) {
                preview.copy(&window);
                return glib::Propagation::Stop;
            }
            if preview.next.get_visible()
                && !modifiers.intersects(gtk::accelerator_get_default_mod_mask())
                && preview.selection().is_none()
            {
                match key {
                    gtk::gdk::Key::Left => preview.step(&window, false),
                    gtk::gdk::Key::Right => preview.step(&window, true),
                    _ => return glib::Propagation::Proceed,
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "run by CI on a private Xvfb display"]
fn the_first_selection_and_each_change_update_the_copy_hint() {
    assert_eq!(std::env::var("YEET_XVFB").as_deref(), Ok("1"));
    gtk::init().unwrap();
    let item = serde_json::from_value(serde_json::json!({"path": "notes.txt"})).unwrap();
    let preview = Preview::new(Weak::new(), item);
    let window = gtk::Window::new();
    let view = gtk::TextView::new();
    let buffer = view.buffer();
    buffer.set_text("日程\n午後2時30分");
    buffer.place_cursor(&buffer.start_iter());
    preview.content.append(&view);
    preview.content.append(&preview.footer(&window));
    window.set_child(Some(&preview.content));
    preview.track_passage(&view);
    window.present();
    view.grab_focus();
    preview.show_hint();
    let check = |key: &str| {
        assert!(preview.hint.is_child_visible());
        assert_eq!(preview.hint.text(), tr(key));
    };
    check("preview_path_hint");
    // Shift+End moves just the insertion mark. There may be no second
    // mark-set signal before the user decides whether to copy.
    let cursor = buffer.get_insert();
    buffer.move_mark(&cursor, &buffer.iter_at_offset(2));
    check("preview_selection_hint");
    preview.copied(tr("selection_copied"));
    assert!(preview.confirmation.is_child_visible());
    buffer.move_mark(&cursor, &buffer.iter_at_offset(1));
    check("preview_selection_hint");
    buffer.move_mark(&cursor, &buffer.start_iter());
    check("preview_path_hint");
    window.close();
}

#[test]
fn browse_only_pictures_and_follow_the_current_id_as_the_shelf_changes() {
    let mut items = ["old.WEBP", "notes.txt", "photo.JPG", "manual.pdf", "新.png"]
        .map(|path| serde_json::from_value::<ShelfItem>(serde_json::json!({"path": path})).unwrap())
        .to_vec();
    let current = items[2].id;
    assert_eq!(image_neighbours(&items, current), (Some(0), Some(4)));
    assert_eq!(image_neighbours(&items, items[1].id), (None, None));
    assert_eq!(image_neighbours(&items, items[0].id), (None, Some(2)));
    assert_eq!(image_neighbours(&items, items[4].id), (Some(2), None));
    items.remove(0);
    assert_eq!(image_neighbours(&items, current), (None, Some(3)));
    items.remove(1);
    assert_eq!(image_neighbours(&items, current), (None, None));
}
