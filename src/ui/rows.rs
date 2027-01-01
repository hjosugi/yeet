//! Shelf rows and their per-item actions. Callbacks use the stable item
//! identity even if a later drop inserts a new row before this one.

use super::drag_source::{drag_hint, offers_text};
use super::preview::{excerpt_line, is_image, is_pdf, is_text};
use super::{Ui, add_drag_source, open_path, set_button_accessibility};
use gtk::{gdk, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::ShelfItem;

thread_local! {
    static THUMBNAIL_CACHE: RefCell<HashMap<PathBuf, gdk::Texture>> = RefCell::new(HashMap::new());
}

pub(super) fn invalidate_thumbnail(path: &Path) {
    THUMBNAIL_CACHE.with(|cache| cache.borrow_mut().remove(path));
}

// Distinguish Client/January/plan.txt and Office/January/plan.txt without
// putting the whole absolute path on every row.
pub(super) fn display_titles(items: &[ShelfItem]) -> Vec<String> {
    let mut titles: Vec<_> = items.iter().map(ShelfItem::display_name).collect();
    let mut groups = HashMap::<_, Vec<_>>::new();
    for (index, item) in items.iter().enumerate() {
        if !item.managed
            && let Some(parent) = item.path.parent()
        {
            groups
                .entry(item.path.file_name())
                .or_default()
                .push((index, parent));
        }
    }
    for group in groups.values().filter(|g| g.len() > 1) {
        let distinct = group
            .iter()
            .map(|(_, parent)| *parent)
            .collect::<HashSet<_>>()
            .len();
        for depth in 1.. {
            let labels: Vec<_> = group
                .iter()
                .map(|&(_, parent)| {
                    parent
                        .ancestors()
                        .nth(depth)
                        .and_then(|base| parent.strip_prefix(base).ok())
                        .unwrap_or(parent)
                })
                .collect();
            if labels.iter().collect::<HashSet<_>>().len() == distinct {
                for (&(index, _), label) in group.iter().zip(labels) {
                    titles[index] = format!("{} · {}", label.display(), titles[index]);
                }
                break;
            }
        }
    }
    titles
}

#[test]
fn same_names_use_just_enough_of_the_parent_path() {
    let items: Vec<ShelfItem> = [
        "work/Client/January/plan.txt",
        "work/Office/January/plan.txt",
        "work/Office/January/plan.txt",
        "work/Office/readme",
    ]
    .map(|path| serde_json::from_value(serde_json::json!({"path": path})).unwrap())
    .into();
    assert_eq!(
        display_titles(&items),
        [
            "Client/January · plan.txt",
            "Office/January · plan.txt",
            "Office/January · plan.txt",
            "readme",
        ]
    );
}

fn pin_hint(item: &ShelfItem, temporary: bool) -> String {
    let action = tr(if item.pinned {
        "unpin_item"
    } else {
        "pin_item"
    });
    let mut lines = vec![
        action,
        tr(if temporary {
            "pin_temporary"
        } else {
            "pin_saved"
        }),
    ];
    if !item.managed {
        lines.push(tr("pin_reference"));
    }
    lines.join("\n")
}

#[test]
fn pin_hints_distinguish_originals_from_shelf_copies_and_temporary_pins() {
    let mut item: ShelfItem =
        serde_json::from_value(serde_json::json!({"path": "chart.png"})).unwrap();
    for pinned in [false, true] {
        item.pinned = pinned;
        for managed in [false, true] {
            item.managed = managed;
            for temporary in [false, true] {
                let text = pin_hint(&item, temporary);
                assert!(text.starts_with(tr(if pinned { "unpin_item" } else { "pin_item" })));
                assert_eq!(text.contains(tr("pin_reference")), !managed);
                assert_eq!(text.contains(tr("pin_temporary")), temporary);
                assert_eq!(text.contains(tr("pin_saved")), !temporary);
            }
        }
    }
}

impl Ui {
    pub(super) fn item_row(
        self: &Rc<Self>,
        item: &ShelfItem,
        title: String,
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
        let passage = offers_text(item) && item.shortcut_uri().is_none();
        name.set_ellipsize(if passage {
            gtk::pango::EllipsizeMode::End
        } else {
            gtk::pango::EllipsizeMode::Middle
        });
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
        name.set_attributes(Some(&attrs));
        // Caps only the *requested* width, so a long name never widens the
        // shelf while still expanding into whatever the row has spare.
        name.set_max_width_chars(12);
        let tooltip = if let Some(link) = item.shortcut_uri() {
            format!("{}\n{}", excerpt_line(link, 96), tr("copy_to_body"))
        } else if passage {
            format!("{title}\n{}", tr("copy_to_body"))
        } else if let Some(source) = item.source_uri.as_deref() {
            format!(
                "{title}\n{}\n{}",
                excerpt_line(source, 96),
                tr("source_hint")
            )
        } else if item.managed {
            title.clone()
        } else {
            item.path.display().to_string()
        };
        let weak = Rc::downgrade(self);
        let id = item.id;
        let detail = tooltip.clone();
        let path = item.path.clone();
        row_tooltip(&name, move |tooltip| {
            let Some(ui) = weak.upgrade() else {
                return false;
            };
            if !path.exists() {
                tooltip.set_text(Some(&format!("{detail}\n{}", tr("missing_file"))));
                return true;
            }
            let hint = {
                let selected = ui.selected.borrow();
                let include_selection = selected.contains(&id);
                drag_hint(ui.model.borrow().items().iter().filter(|other| {
                    other.id == id || (include_selection && selected.contains(&other.id))
                }))
            };
            let text = if passage && let Some(excerpt) = super::preview::text_excerpt(&path) {
                format!("{excerpt}\n{}\n{hint}", tr("copy_to_body"))
            } else {
                format!("{detail}\n{hint}")
            };
            tooltip.set_text(Some(&text));
            true
        });
        let pin = row_button(
            "view-pin-symbolic",
            pin_hint(item, self.model.borrow().is_temporary()),
            "",
        );
        if item.pinned {
            pin.add_css_class("pinned");
        }
        let can_preview = is_text(&item.path) || is_pdf(&item.path) || is_image(&item.path);
        let preview = if can_preview {
            row_button("view-reveal-symbolic", tr("preview_item"), "Space Enter")
        } else {
            row_button("document-open-symbolic", tr("open"), "Space Enter")
        };
        // Delete acts on the selection, whereas this button only affects its row.
        let remove = row_button("window-close-symbolic", tr("remove_one"), "");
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
        // Also check on interaction for filesystems without notifications.
        let update_name = {
            let title = title.clone();
            // At large font sizes, prefer wrapping before a short file
            // extension to splitting the letters of the extension itself.
            // Keep the path, tooltip and accessible name unchanged.
            let title = match title.rsplit_once('.') {
                _ if item.mime_type.as_deref() == Some("image/png")
                    && title.starts_with("image-") =>
                {
                    // Let the dimensions stay together at large text scales.
                    title.replacen("image-", "image-\u{200b}", 1)
                }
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
                    name.set_text(&format!("{} · {title}", tr("missing_short")));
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
            tr("item_pinned").replace("{name}", &title)
        } else {
            title
        };
        let accessible_description =
            format!("{tooltip}\n{}\n{}", tr("row_help"), tr("drag_result"));
        row.update_property(&[
            gtk::accessible::Property::Label(&accessible_name),
            gtk::accessible::Property::Description(&accessible_description),
            gtk::accessible::Property::KeyShortcuts("Space Enter Ctrl+C Delete Shift+F10"),
        ]);
        row.update_relation(&[
            gtk::accessible::Relation::PosInSet((index + 1) as i32),
            gtk::accessible::Relation::SetSize(item_count as i32),
        ]);
        {
            let ui = self.clone();
            preview.connect_clicked(move |_| {
                let Some(index) = ui.item_index(id) else {
                    return;
                };
                if !ui.selected.borrow().contains(&id) {
                    ui.focus_row(index, false);
                }
                let path = ui.model.borrow().items()[index].path.clone();
                ui.preview_path(&path);
            });
        }
        {
            let ui = self.clone();
            pin.connect_clicked(move |_| {
                let Some(index) = ui.item_index(id) else {
                    return;
                };
                if let Err(error) = ui.model.borrow_mut().toggle_pinned(index) {
                    eprintln!("yeet: {error:#}");
                    return;
                }
                // Keep the pin under the pointer even when no row is
                // selected or the selection starts above the viewport.
                ui.rebuild_rows();
                ui.focus_row_without_selection(index);
            });
        }
        {
            let ui = self.clone();
            remove.connect_clicked(move |_| ui.remove_item(id));
        }
        attach_context_menu(&row, &content, self, item.id);
        add_drag_source(&content, self, Some(item.id));
        row
    }
}

// GTK can still query the row under the pointer after its menu opens.
// The resulting tooltip would cover the first actions in the menu.
fn row_tooltip(widget: &impl IsA<gtk::Widget>, show: impl Fn(&gtk::Tooltip) -> bool + 'static) {
    widget.set_has_tooltip(true);
    widget.connect_query_tooltip(move |widget, _, _, _, tooltip| {
        let in_menu = widget
            .root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus.ancestor(gtk::Popover::static_type()).is_some());
        !in_menu && show(tooltip)
    });
}

fn row_button(icon: &str, label: impl AsRef<str> + 'static, shortcut: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.add_css_class("row-action");
    set_button_accessibility(&button, label.as_ref(), shortcut);
    row_tooltip(&button, move |tooltip| {
        tooltip.set_text(Some(label.as_ref()));
        true
    });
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
                    if picture.root().is_none() {
                        return;
                    }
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

fn attach_context_menu(row: &gtk::ListBoxRow, widget: &gtk::Box, ui: &Rc<Ui>, id: Uuid) {
    // Build a menu only for the row the user actually opens. Hundreds
    // of shelf rows should not mean hundreds of hidden popovers.
    let ui = Rc::downgrade(ui);
    let anchor = row.downgrade();
    let show = move |parent: Option<gtk::Widget>, x: f64| {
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
        let popover = gtk::Popover::new();
        popover.set_parent(&parent);
        // Keep both lines of the filename readable whether GTK puts the
        // menu above or below the row. Retain the pointer's horizontal aim.
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, 0, 1, parent.height())));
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
            let selected = ui.selected.borrow();
            let text = ui
                .model
                .borrow()
                .items()
                .iter()
                .filter(|item| selected.contains(&item.id))
                .all(offers_text);
            drop(selected);
            let copy = tr(if text { "copy_text" } else { "copy_files" });
            action(&format!("{copy} ({count})")).connect_clicked(move |_| owner.copy_selected());
            action(&format!("{} ({count})", tr("remove_item")))
                .connect_clicked(move |_| ui.remove_selected());
        } else {
            let row = ui.model.borrow().items()[index].clone();
            let open = action(tr("open"));
            let exists = row.is_available();
            open.set_sensitive(exists);
            let item = row.clone();
            let owner = ui.clone();
            open.connect_clicked(move |_| {
                if item.is_available() {
                    open_path(&item.path);
                } else {
                    owner.report_missing(&item.path);
                }
            });
            let item = row.path.clone();
            let owner = ui.clone();
            action(tr("reveal")).connect_clicked(move |_| owner.reveal_path(&item));
            let copy = action(tr(if !row.managed {
                "copy_path"
            } else if row.shortcut_uri().is_some() {
                "copy_link"
            } else if offers_text(&row) {
                "copy_text"
            } else if row.mime_type.as_deref() == Some("image/png") {
                "copy_image"
            } else {
                "copy_content"
            }));
            copy.set_sensitive(exists);
            if row.shortcut_uri().is_none()
                && let Some(source) = row.source_uri.clone()
            {
                let source_button = action(tr("copy_source"));
                source_button.set_tooltip_text(Some(&source));
                source_button.connect_clicked(move |_| {
                    if let Some(display) = gdk::Display::default() {
                        display.clipboard().set_text(&source);
                    }
                });
            }
            let owner = ui.clone();
            copy.connect_clicked(move |_| {
                if row.managed {
                    owner.copy_selected();
                } else if !row.is_available() {
                    owner.report_missing(&row.path);
                } else if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&row.path.to_string_lossy());
                }
            });
            action(tr("remove_item")).connect_clicked(move |_| ui.remove_item(id));
        }
        popover.set_child(Some(&menu));
        let anchor = anchor.clone();
        popover.connect_closed(move |popover| {
            // Returning through normal list navigation selects only the
            // focused row. Restore focus before removing the focused menu.
            if let Some(row) = anchor.upgrade()
                && row.root().is_some()
            {
                row.grab_focus();
            }
            popover.unparent();
        });
        popover.popup();
    };
    let keys = gtk::EventControllerKey::new();
    let on_key = show.clone();
    keys.connect_key_pressed(move |controller, key, _, modifiers| {
        if (key == gdk::Key::Menu
            || (key == gdk::Key::F10 && modifiers.contains(gdk::ModifierType::SHIFT_MASK)))
            && let Some(row) = controller.widget()
            && row.has_focus()
        {
            let x = f64::from(row.width()) / 3.0;
            on_key(Some(row), x);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    row.add_controller(keys);
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_SECONDARY);
    let on_click = show.clone();
    click.connect_pressed(move |gesture, _, x, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        on_click(gesture.widget(), x);
    });
    widget.add_controller(click);
    let long_press = gtk::GestureLongPress::new();
    // Pausing before moving the mouse should still start a drag. A menu
    // here would also consume the next click outside it.
    long_press.set_touch_only(true);
    long_press.connect_pressed(move |gesture, x, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        show(gesture.widget(), x);
    });
    widget.add_controller(long_press);
}
