//! Shelf rows and their per-item actions. Callbacks use the stable item
//! identity even if a later drop inserts a new row before this one.

use super::preview::{is_image, is_pdf, is_text};
use super::{Ui, add_drag_source, open_path, set_button_accessibility};
use gtk::{gdk, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::ShelfItem;

thread_local! {
    static THUMBNAIL_CACHE: RefCell<HashMap<PathBuf, gdk::Texture>> = RefCell::new(HashMap::new());
}

impl Ui {
    pub(super) fn item_row(
        self: &Rc<Self>,
        item: &ShelfItem,
        title: &str,
        duplicate: bool,
        index: usize,
        item_count: usize,
    ) -> gtk::ListBoxRow {
        let row = gtk::ListBoxRow::new();
        row.add_css_class("shelf-row");
        row.set_focusable(true);
        row.set_activatable(true);
        row.set_accessible_role(gtk::AccessibleRole::Option);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        content.set_margin_top(3);
        content.set_margin_bottom(3);
        content.set_margin_start(6);
        content.set_margin_end(4);

        let icon = item_icon(&item.path);
        let mut title = title.to_owned();
        if !item.managed
            && duplicate
            && let Some(parent) = item.path.parent().and_then(Path::file_name)
        {
            title = format!("{} · {title}", parent.to_string_lossy());
        }
        let name = gtk::Label::new(None);
        name.set_hexpand(true);
        // `halign: Start` would shrink the label to its natural width and
        // strand the space `hexpand` won, so the name is filled to the row
        // and left-aligned inside itself instead.
        name.set_halign(gtk::Align::Fill);
        name.set_xalign(0.0);
        name.set_wrap(true);
        name.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        name.set_lines(2);
        // Keep both ends of a file name. A shared prefix often hides
        // the only difference between two revisions. Avoid injecting
        // hyphens into file names when wrapping them onto a second line.
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
        name.set_attributes(Some(&attrs));
        // Caps only the *requested* width, so a long name never widens the
        // shelf while still expanding into whatever the row has spare.
        name.set_max_width_chars(12);
        let tooltip = if item.managed {
            title.clone()
        } else {
            item.path.display().to_string()
        };
        name.set_has_tooltip(true);
        let weak = Rc::downgrade(self);
        let id = item.id;
        let detail = tooltip.clone();
        let path = item.path.clone();
        name.connect_query_tooltip(move |_, _, _, _, tooltip| {
            let Some(ui) = weak.upgrade() else {
                return false;
            };
            if !path.exists() {
                tooltip.set_text(Some(&format!("{detail}\n{}", tr("missing_file"))));
                return true;
            }
            let selected = ui.selected.borrow();
            let pinned = ui.model.borrow().items().iter().any(|other| {
                other.pinned
                    && (other.id == id || (selected.contains(&id) && selected.contains(&other.id)))
            });
            let text = if pinned {
                format!("{detail}\n{}", tr("drag_pinned"))
            } else if cfg!(target_os = "linux") {
                format!("{detail}\n{}", tr("drag_copy"))
            } else {
                detail.clone()
            };
            tooltip.set_text(Some(&text));
            true
        });
        let pin = row_button(
            "view-pin-symbolic",
            tr(if item.pinned {
                "unpin_item"
            } else {
                "pin_item"
            }),
            "",
        );
        if item.pinned {
            pin.add_css_class("pinned");
        }
        let can_preview = is_text(&item.path) || is_pdf(&item.path) || is_image(&item.path);
        let preview = if can_preview {
            row_button("view-reveal-symbolic", tr("preview_item"), "Space or Enter")
        } else {
            row_button("document-open-symbolic", tr("open"), "Space or Enter")
        };
        let remove = row_button("window-close-symbolic", tr("remove_item"), "Delete");
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        actions.add_css_class("row-actions");
        actions.set_accessible_role(gtk::AccessibleRole::Group);
        actions.update_property(&[gtk::accessible::Property::Label(tr("item_actions"))]);
        for button in [&preview, &pin, &remove] {
            actions.append(button);
        }
        if item.pinned {
            actions.add_css_class("has-pin");
        }
        if self.settings.borrow().reduced_motion {
            actions.add_css_class("no-motion");
        }
        content.append(&icon);
        content.append(&name);
        content.append(&actions);
        row.set_child(Some(&content));
        // A file may move away and back in Files without a shelf edit.
        // Check it on interaction and when coming back to a missing row,
        // without keeping a filesystem monitor for every shelf item.
        let update_name = {
            let title = title.clone();
            // At large font sizes, prefer wrapping before a short file
            // extension to splitting the letters of the extension itself.
            // Keep the path, tooltip and accessible name unchanged.
            let title = match title.rsplit_once('.') {
                Some((stem, suffix))
                    if !item.managed && !stem.is_empty() && (1..=8).contains(&suffix.len()) =>
                {
                    format!("{stem}\u{200b}.{suffix}")
                }
                _ => title,
            };
            let path = item.path.clone();
            let preview = preview.clone();
            move || {
                let available = path.exists();
                preview.set_sensitive(available);
                if available {
                    name.set_text(&title);
                } else {
                    name.set_text(&format!("{} · {title}", tr("missing_file")));
                }
            }
        };
        update_name();
        {
            let check = update_name.clone();
            let preview = preview.clone();
            row.connect_state_flags_changed(move |row, old| {
                if !preview.is_sensitive()
                    && old.contains(gtk::StateFlags::BACKDROP)
                    && !row.state_flags().contains(gtk::StateFlags::BACKDROP)
                {
                    check();
                }
            });
        }
        attach_row_action_reveal(&row, &actions, update_name);
        let accessible_name = if item.pinned {
            format!("{title}, pinned")
        } else {
            title
        };
        let accessible_description = format!(
            "{}. Space or Enter previews, Ctrl+C copies, and Delete removes this item.",
            tooltip
        );
        row.update_property(&[
            gtk::accessible::Property::Label(&accessible_name),
            gtk::accessible::Property::Description(&accessible_description),
            gtk::accessible::Property::KeyShortcuts("Space Enter Ctrl+C Delete"),
        ]);
        row.update_relation(&[
            gtk::accessible::Relation::PosInSet((index + 1) as i32),
            gtk::accessible::Relation::SetSize(item_count as i32),
        ]);
        {
            let ui = self.clone();
            let path = item.path.clone();
            preview.connect_clicked(move |_| ui.preview_path(&path));
        }
        {
            let ui = self.clone();
            pin.connect_clicked(move |_| {
                if let Some(index) = ui.item_index(id)
                    && let Err(error) = ui.model.borrow_mut().toggle_pinned(index)
                {
                    eprintln!("yeet: {error:#}");
                }
                ui.refresh();
            });
        }
        {
            let ui = self.clone();
            remove.connect_clicked(move |_| ui.remove_item(id));
        }
        attach_context_menu(&content, self, item.id, item.path.clone());
        add_drag_source(&content, self, Some(item.id));
        row
    }
}

fn row_button(icon: &str, label: &str, shortcut: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.add_css_class("row-action");
    button.set_tooltip_text(Some(label));
    set_button_accessibility(&button, label, shortcut);
    button
}

fn attach_row_action_reveal(
    row: &gtk::ListBoxRow,
    actions: &gtk::Box,
    update_name: impl Fn() + Clone + 'static,
) {
    let hovered = Rc::new(Cell::new(false));
    let focused = Rc::new(Cell::new(false));

    let motion = gtk::EventControllerMotion::new();
    {
        let actions = actions.clone();
        let hovered = hovered.clone();
        let update_name = update_name.clone();
        motion.connect_enter(move |_, _, _| {
            update_name();
            hovered.set(true);
            actions.add_css_class("actions-revealed");
        });
    }
    {
        let actions = actions.clone();
        let hovered = hovered.clone();
        let focused = focused.clone();
        motion.connect_leave(move |_| {
            hovered.set(false);
            if !focused.get() {
                actions.remove_css_class("actions-revealed");
            }
        });
    }
    row.add_controller(motion);

    let focus = gtk::EventControllerFocus::new();
    {
        let actions = actions.clone();
        let focused = focused.clone();
        focus.connect_enter(move |_| {
            update_name();
            focused.set(true);
            actions.add_css_class("actions-revealed");
        });
    }
    {
        let actions = actions.clone();
        focus.connect_leave(move |_| {
            focused.set(false);
            if !hovered.get() {
                actions.remove_css_class("actions-revealed");
            }
        });
    }
    row.add_controller(focus);
}

pub(super) fn item_icon(path: &Path) -> gtk::Widget {
    if is_image(path) {
        // A picture requests its full natural size. Use a fixed icon slot
        // so a wide thumbnail cannot crowd out the name or resize a row.
        let picture = gtk::Image::from_icon_name("image-x-generic-symbolic");
        picture.set_pixel_size(32);
        let path = path.to_path_buf();
        if let Some(texture) = THUMBNAIL_CACHE.with(|cache| cache.borrow().get(&path).cloned()) {
            picture.set_paintable(Some(&texture));
        } else {
            let file = gio::File::for_path(&path);
            let within_cap = file
                .query_info(
                    "standard::size",
                    gio::FileQueryInfoFlags::NONE,
                    gio::Cancellable::NONE,
                )
                .is_ok_and(|info| info.size() <= 20 * 1024 * 1024);
            if within_cap {
                let picture = picture.clone();
                glib::spawn_future_local(async move {
                    let Ok((bytes, _)) = file.load_bytes_future().await else {
                        return;
                    };
                    let Ok(texture) = gdk::Texture::from_bytes(&bytes) else {
                        return;
                    };
                    picture.set_paintable(Some(&texture));
                    THUMBNAIL_CACHE.with(|cache| {
                        let mut cache = cache.borrow_mut();
                        if cache.len() >= 128 {
                            cache.clear();
                        }
                        cache.insert(path, texture);
                    });
                });
            }
        }
        return picture.upcast();
    }
    let file = gio::File::for_path(path);
    let image = file
        .query_info(
            "standard::icon",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .ok()
        .and_then(|info| info.icon())
        .map(|icon| gtk::Image::from_gicon(&icon))
        .unwrap_or_else(|| {
            gtk::Image::from_icon_name(if path.is_dir() {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            })
        });
    image.set_pixel_size(32);
    image.upcast()
}

fn attach_context_menu(widget: &impl IsA<gtk::Widget>, ui: &Rc<Ui>, id: Uuid, path: PathBuf) {
    // Build a menu only for the row the user actually opens. Hundreds
    // of shelf rows should not mean hundreds of hidden popovers.
    let ui = Rc::downgrade(ui);
    let show = move |parent: Option<gtk::Widget>, x: f64, y: f64| {
        let (Some(parent), Some(ui)) = (parent, ui.upgrade()) else {
            return;
        };
        let Some(index) = ui.item_index(id) else {
            return;
        };
        if !ui.selected.borrow().contains(&id) {
            ui.focus_row(index, false);
        }
        let count = ui.selected.borrow().len();
        let managed = ui.model.borrow().items()[index].managed;
        let popover = gtk::Popover::new();
        popover.set_parent(&parent);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let action = |label: &str| {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            button.add_css_class("context-action");
            menu.append(&button);
            let weak = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = weak.upgrade() {
                    popover.popdown();
                }
            });
            button
        };
        if count > 1 {
            let owner = ui.clone();
            action(&format!("{} ({count})", tr("copy_selection")))
                .connect_clicked(move |_| owner.copy_selected());
            action(&format!("{} ({count})", tr("remove_item")))
                .connect_clicked(move |_| ui.remove_selected());
        } else {
            let open = action(tr("open"));
            let exists = path.exists();
            open.set_sensitive(exists);
            let item = path.clone();
            let owner = ui.clone();
            open.connect_clicked(move |_| {
                if item.exists() {
                    open_path(&item);
                } else {
                    owner.report_missing(&item);
                }
            });
            let item = path.clone();
            action(tr("reveal")).connect_clicked(move |_| {
                if let Some(parent) = item.parent() {
                    open_path(parent);
                }
            });
            let copy = action(tr(if managed { "copy_content" } else { "copy_path" }));
            copy.set_sensitive(!managed || exists);
            let item = path.clone();
            let owner = ui.clone();
            copy.connect_clicked(move |_| {
                if managed {
                    owner.copy_selected();
                } else if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&item.to_string_lossy());
                }
            });
            action(tr("remove_item")).connect_clicked(move |_| ui.remove_item(id));
        }
        popover.set_child(Some(&menu));
        popover.connect_closed(|popover| popover.unparent());
        popover.popup();
    };
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_SECONDARY);
    let on_click = show.clone();
    click.connect_pressed(move |gesture, _, x, y| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        on_click(gesture.widget(), x, y);
    });
    widget.add_controller(click);
    let long_press = gtk::GestureLongPress::new();
    // Pausing before moving the mouse should still start a drag. A menu
    // here would also consume the next click outside it.
    long_press.set_touch_only(true);
    long_press.connect_pressed(move |gesture, x, y| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        show(gesture.widget(), x, y);
    });
    widget.add_controller(long_press);
}
