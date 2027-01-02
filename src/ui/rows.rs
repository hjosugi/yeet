//! Shelf rows and their per-item actions. Callbacks use the stable item
//! identity even if a later drop inserts a new row before this one.

use super::drag_source::{SelectionContent, drag_hint, offers_text, text_copy};
use super::preview::{is_image, is_pdf, is_text};
use super::{Ui, add_drag_source, open_path, set_button_accessibility};
use gtk::{gdk, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::{ShelfItem, excerpt_line};

// Remember how many folder components a row needed, not their names.
// A sibling may have just left the shelf, or this file may have moved.
// Keep this information only while the row is present.
#[derive(Default)]
pub(super) struct RowTitles {
    depths: HashMap<Uuid, usize>,
}

impl RowTitles {
    pub(super) fn update(&mut self, items: &[ShelfItem]) {
        let mut groups = HashMap::<_, Vec<_>>::new();
        let previous = std::mem::take(&mut self.depths);
        for item in items {
            if !item.managed
                && let Some(parent) = item.path.parent()
            {
                groups
                    .entry(item.path.file_name())
                    .or_default()
                    .push((item.id, parent));
            }
        }
        for group in groups.values() {
            if let [(id, _)] = group.as_slice() {
                if let Some(&depth) = previous.get(id) {
                    self.depths.insert(*id, depth);
                }
                continue;
            }
            // Distinguish Client/January/plan.txt and Office/January/plan.txt
            // without putting an absolute path on every row.
            let distinct = group
                .iter()
                .map(|(_, parent)| *parent)
                .collect::<HashSet<_>>()
                .len();
            for depth in 1.. {
                let labels: HashSet<_> = group
                    .iter()
                    .map(|(_, parent)| suffix(parent, depth))
                    .collect();
                if labels.len() == distinct {
                    self.depths.extend(group.iter().map(|&(id, _)| (id, depth)));
                    break;
                }
            }
        }
    }

    pub(super) fn title(&self, item: &ShelfItem) -> String {
        let title = item.display_name();
        if let Some(&depth) = self.depths.get(&item.id)
            && let Some(parent) = item.path.parent()
        {
            return format!("{} · {title}", suffix(parent, depth).display());
        }
        title
    }

    pub(super) fn preview(&self, item: &ShelfItem) -> String {
        qualified_title(item, &self.title(item))
    }
}

fn suffix(parent: &Path, depth: usize) -> &Path {
    parent
        .ancestors()
        .nth(depth)
        .and_then(|base| parent.strip_prefix(base).ok())
        .unwrap_or(parent)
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
    let mut titles = RowTitles::default();
    titles.update(&items);
    assert_eq!(
        items
            .iter()
            .map(|item| titles.title(item))
            .collect::<Vec<_>>(),
        [
            "Client/January · plan.txt",
            "Office/January · plan.txt",
            "Office/January · plan.txt",
            "readme",
        ]
    );
}

#[test]
fn a_remaining_revision_keeps_its_folder_until_it_leaves_the_shelf() {
    let mut items: Vec<ShelfItem> = serde_json::from_value(serde_json::json!([
        {"path": "work/確定/January/Workshop.png"},
        {"path": "work/予告/January/Workshop.png"}
    ]))
    .unwrap();
    let mut titles = RowTitles::default();
    titles.update(&items);
    items.remove(0);
    titles.update(&items);
    assert_eq!(titles.title(&items[0]), "予告/January · Workshop.png");
    assert_eq!(titles.preview(&items[0]), titles.title(&items[0]));
    items[0].path = "work/予告/February/Workshop.png".into();
    titles.update(&items);
    assert_eq!(titles.title(&items[0]), "予告/February · Workshop.png");
    titles.update(&[]);
    titles.update(&items);
    assert_eq!(titles.title(&items[0]), "Workshop.png");
}

// Derive the folder from today's path, never from an old saved title
// or the private directory holding a snippet.
fn qualified_title(item: &ShelfItem, title: &str) -> String {
    if !item.managed
        && let Some(folder) = item.path.parent().and_then(Path::file_name)
        && title == item.display_name()
    {
        return format!("{} · {title}", folder.to_string_lossy());
    }
    title.to_owned()
}

#[test]
fn the_preview_keeps_its_folder_after_cleanup_restart_and_unpin() {
    let mut items: Vec<ShelfItem> = serde_json::from_value(serde_json::json!([
        {"path": "Work/Draft/report.txt"},
        {"path": "Work/Final/report.txt", "pinned": true},
        {"path": "private/note.txt", "managed": true, "pinned": true, "name": "Quote"}
    ]))
    .unwrap();
    let mut titles = RowTitles::default();
    titles.update(&items);
    assert_eq!(titles.preview(&items[1]), "Final · report.txt");
    items.remove(0);
    let saved = serde_json::to_vec(&items).unwrap();
    let mut restored: Vec<ShelfItem> = serde_json::from_slice(&saved).unwrap();
    let mut titles = RowTitles::default();
    titles.update(&restored);
    assert_eq!(titles.preview(&restored[0]), "Final · report.txt");
    assert_eq!(titles.preview(&restored[1]), "Quote");
    restored[0].path = "Work/Released/report.txt".into();
    assert_eq!(titles.preview(&restored[0]), "Released · report.txt");
    restored[0].pinned = false;
    assert_eq!(titles.preview(&restored[0]), "Released · report.txt");
}

// Wrapping hints belong only to the visible label, never a path, the
// accessible name, the clipboard or the shortcut.
fn row_title(item: &ShelfItem, title: String) -> String {
    if let Some(caption) = item.link_title()
        && let Some(uri) = item.shortcut_uri()
    {
        return format!("{caption}\n{}", excerpt_line(uri, 96));
    }
    // A pasted picture can look identical to a web clipping. Show the
    // site on the latter while keeping the attachment's actual filename.
    if item.managed
        && let Some(source) = item.source_uri.as_deref()
        && is_image(&item.path)
        && let Ok(uri) = glib::Uri::parse(source, glib::UriFlags::NONE)
        && let Some(host) = uri.host().filter(|host| !host.is_empty())
    {
        return format!("{title}\n{host}");
    }
    match title.rsplit_once('.') {
        _ if item.mime_type.as_deref() == Some("image/png") && title.starts_with("image-") => {
            // Let the dimensions stay together at large text scales.
            title.replacen("image-", "image-\u{200b}", 1)
        }
        Some((stem, suffix))
            if !item.managed && !stem.is_empty() && (1..=8).contains(&suffix.len()) =>
        {
            format!("{stem}\u{200b}.{suffix}")
        }
        _ => title,
    }
}

#[test]
fn only_the_web_picture_shows_its_site_below_the_attachment_name() {
    let mut picture: ShelfItem = serde_json::from_value(serde_json::json!({
        "path": "private/image-175x161.png", "managed": true, "mime_type": "image/png",
        "source_uri": "https://gallery.example.org/results?item=123#figure"
    }))
    .unwrap();
    let caption = |item: &ShelfItem| row_title(item, item.display_name());
    assert_eq!(caption(&picture), "image-175x161.png\ngallery.example.org");
    assert_eq!(picture.display_name(), "image-175x161.png");
    assert_eq!(picture.shortcut_uri(), None);
    picture.source_uri = None;
    assert_eq!(caption(&picture), "image-\u{200b}175x161.png");
}

fn pin_action(item: &ShelfItem) -> &'static str {
    tr(if item.pinned {
        "unpin_item"
    } else {
        "pin_item"
    })
}

fn pin_help(item: &ShelfItem, temporary: bool, heading: &str) -> String {
    let mut lines = vec![heading];
    if item.pinned {
        lines.push(tr("unpin_result"));
    }
    if temporary {
        lines.push(tr("pin_temporary"));
    }
    if !item.managed {
        lines.push(tr("pin_reference"));
    }
    lines.join("\n")
}

// Keep the full restoration policy in Settings and the spoken description.
// A tooltip spanning several rows hides the next revision at large text sizes.
fn pin_description(item: &ShelfItem, temporary: bool, title: &str) -> String {
    let mut text = pin_help(item, temporary, title);
    if !item.pinned && !temporary {
        text.push('\n');
        text.push_str(tr("pin_saved"));
    }
    text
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
                let text = pin_description(&item, temporary, "chart.png");
                let tooltip = pin_help(&item, temporary, pin_action(&item));
                assert_eq!(
                    pin_action(&item),
                    tr(if pinned { "unpin_item" } else { "pin_item" })
                );
                for message in [&text, &tooltip] {
                    assert_eq!(message.contains(tr("pin_reference")), !managed);
                    assert_eq!(message.contains(tr("unpin_result")), pinned);
                    assert_eq!(message.contains(tr("pin_temporary")), temporary);
                }
                assert!(tooltip.starts_with(pin_action(&item)));
                assert!(!tooltip.contains(tr("pin_saved")));
                assert_eq!(text.contains(tr("pin_saved")), !pinned && !temporary);
            }
        }
    }
}

fn action_button(icon: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.add_css_class("row-action");
    button
}

// Both the label and the button descriptions follow the chosen revision.
// Keep a separate display string because it has invisible wrapping hints.
struct RowCaption {
    title: String,
    path: PathBuf,
    label: gtk::Label,
    preview: gtk::Button,
    remove: gtk::Button,
    rendered: RefCell<String>,
}

impl RowCaption {
    fn update(&self, item: &ShelfItem) -> String {
        let title = if item.pinned {
            qualified_title(item, &self.title)
        } else {
            self.title.clone()
        };
        for button in [&self.preview, &self.remove] {
            button.update_property(&[gtk::accessible::Property::Description(&title)]);
        }
        // Give the filename and site, or a link caption and address, one
        // line each. Pango applies the line limit to each paragraph.
        let rendered = row_title(item, title.clone());
        let has_detail = rendered.contains('\n');
        self.label.set_wrap(!has_detail);
        self.label.set_lines(if has_detail { 1 } else { 2 });
        self.rendered.replace(rendered);
        self.check_availability();
        title
    }

    // Also check on interaction for filesystems without notifications.
    fn check_availability(&self) {
        let available = self.path.exists();
        self.preview.set_sensitive(available);
        let title = self.rendered.borrow();
        if available {
            self.label.set_text(title.as_str());
        } else {
            self.label
                .set_text(&format!("{} · {title}", tr("missing_short")));
        }
    }
}

fn update_pin(
    row: &gtk::ListBoxRow,
    actions: &gtk::Box,
    pin: &gtk::Button,
    caption: &RowCaption,
    item: &ShelfItem,
    temporary: bool,
) {
    let title = caption.update(item);
    let name = if item.pinned {
        pin.add_css_class("pinned");
        actions.add_css_class("has-pin");
        tr("item_pinned").replace("{name}", &title)
    } else {
        pin.remove_css_class("pinned");
        actions.remove_css_class("has-pin");
        title.clone()
    };
    row.update_property(&[gtk::accessible::Property::Label(&name)]);
    let description = pin_description(item, temporary, &title);
    pin.update_property(&[
        gtk::accessible::Property::Label(pin_action(item)),
        gtk::accessible::Property::Description(&description),
    ]);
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
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let name = gtk::Label::new(None);
        name.set_hexpand(true);
        // `halign: Start` would shrink the label to its natural width and
        // strand the space `hexpand` won, so the name is filled to the row
        // and left-aligned inside itself instead.
        name.set_halign(gtk::Align::Fill);
        name.set_xalign(0.0);
        name.set_wrap_mode(gtk::pango::WrapMode::WordChar);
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
        let detail = if let Some(link) = item.shortcut_uri() {
            excerpt_line(link, 96)
        } else if passage {
            title.clone()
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
        let id = item.id;
        let single_hint = std::iter::once(item).collect::<SelectionContent>().hint();
        let tooltip = if let Some(hint) = single_hint {
            format!("{detail}\n{hint}")
        } else {
            detail.clone()
        };
        let path = item.path.clone();
        self.row_tooltip(&name, move |ui| {
            if !path.exists() {
                return format!("{detail}\n{}", tr("missing_file"));
            }
            let Some(mut hint) = single_hint else {
                return detail.clone();
            };
            let selected = ui.selected.borrow();
            if selected.len() > 1 && selected.contains(&id) {
                hint = ui
                    .model
                    .borrow()
                    .items()
                    .iter()
                    .filter(|other| selected.contains(&other.id))
                    .collect::<SelectionContent>()
                    .hint()
                    .unwrap_or(hint);
            }
            if passage && let Some(excerpt) = super::preview::text_excerpt(&path) {
                return format!("{excerpt}\n{hint}");
            }
            format!("{detail}\n{hint}")
        });
        // Keep each path readable over neighbouring revisions. The icon
        // and stack handle explain the current drag operation.
        self.row_tooltip(&icon, move |ui| {
            let selected = ui.selected.borrow();
            let include_selection = selected.contains(&id);
            drag_hint(ui.model.borrow().items().iter().filter(|other| {
                other.id == id || (include_selection && selected.contains(&other.id))
            }))
        });
        let can_preview = is_text(&item.path) || is_pdf(&item.path) || is_image(&item.path);
        let preview = if can_preview {
            self.row_button("view-reveal-symbolic", tr("preview_item"), "Space Enter")
        } else {
            self.row_button("document-open-symbolic", tr("open"), "Space Enter")
        };
        // Delete acts on the selection, whereas this button only affects its row.
        let remove = self.row_button("window-close-symbolic", tr("remove_one"), "");
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        actions.set_valign(gtk::Align::Center);
        actions.add_css_class("row-actions");
        actions.set_accessible_role(gtk::AccessibleRole::Group);
        actions.update_property(&[gtk::accessible::Property::Label(tr("item_actions"))]);
        if self.settings.borrow().reduced_motion {
            actions.add_css_class("no-motion");
        }
        // Let a user cancel a press on Preview, Pin or Remove by moving
        // away. Starting a drag there could send the whole selection.
        let draggable = gtk::Box::new(gtk::Orientation::Horizontal, content.spacing());
        draggable.append(&icon);
        draggable.append(&name);
        content.append(&draggable);
        content.append(&actions);
        row.set_child(Some(&content));
        let caption = Rc::new(RowCaption {
            title,
            path: item.path.clone(),
            label: name,
            preview: preview.clone(),
            remove: remove.clone(),
            rendered: RefCell::default(),
        });
        let pin = self.pin_button(&row, &actions, item, caption.clone());
        for button in [&preview, &pin, &remove] {
            actions.append(button);
        }
        {
            let caption = caption.clone();
            let preview = preview.clone();
            row.connect_state_flags_changed(move |row, old| {
                if !preview.is_sensitive()
                    && old.contains(gtk::StateFlags::BACKDROP)
                    && !row.state_flags().contains(gtk::StateFlags::BACKDROP)
                {
                    caption.check_availability();
                }
            });
        }
        attach_row_action_reveal(&row, &actions, move || caption.check_availability());
        let accessible_description =
            format!("{tooltip}\n{}\n{}", tr("row_help"), tr("drag_result"));
        row.update_property(&[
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
                ui.preview_item(index);
            });
        }
        {
            let ui = self.clone();
            remove.connect_clicked(move |_| ui.remove_item(id));
        }
        attach_context_menu(&row, &content, self, item.id);
        add_drag_source(&draggable, self, Some(item.id));
        row
    }

    fn pin_button(
        self: &Rc<Self>,
        row: &gtk::ListBoxRow,
        actions: &gtk::Box,
        item: &ShelfItem,
        caption: Rc<RowCaption>,
    ) -> gtk::Button {
        let id = item.id;
        let pin = action_button("view-pin-symbolic");
        pin.set_focus_on_click(false);
        self.row_tooltip(&pin, move |ui| {
            let model = ui.model.borrow();
            model
                .items()
                .iter()
                .find(|item| item.id == id)
                .map(|item| pin_help(item, model.is_temporary(), pin_action(item)))
                .unwrap_or_default()
        });
        update_pin(
            row,
            actions,
            &pin,
            &caption,
            item,
            self.model.borrow().is_temporary(),
        );
        let ui = self.clone();
        let row = row.downgrade();
        let actions = actions.downgrade();
        pin.connect_clicked(move |pin| {
            let (Some(row), Some(actions)) = (row.upgrade(), actions.upgrade()) else {
                return;
            };
            let Some(index) = ui.item_index(id) else {
                return;
            };
            let change = ui.model.borrow_mut().toggle_pinned(index);
            if let Err(error) = change {
                ui.show_notice(tr("pin_failed"));
                eprintln!("yeet: {error:#}");
                return;
            }
            ui.reset_notice();
            // Updating in place preserves the keyboard button and the
            // scroll position, even when hundreds of rows are selected.
            let model = ui.model.borrow();
            update_pin(
                &row,
                &actions,
                pin,
                &caption,
                &model.items()[index],
                model.is_temporary(),
            );
            ui.update_shelf_actions(model.items());
            drop(model);
            if !ui.selected.borrow().contains(&id) {
                ui.list.unselect_all();
                ui.list.select_row(Some(&row));
            }
            if !pin.is_focus() {
                row.grab_focus();
            }
        });
        pin
    }

    fn row_tooltip(
        self: &Rc<Self>,
        widget: &impl IsA<gtk::Widget>,
        text: impl Fn(&Ui) -> String + 'static,
    ) {
        let weak = Rc::downgrade(self);
        widget.set_has_tooltip(true);
        widget.connect_query_tooltip(move |widget, _, _, keyboard, tooltip| {
            let Some(ui) = weak.upgrade() else {
                return false;
            };
            // GTK can query a row under a menu or just uncovered by a
            // preview. Don't obscure the next action or the chosen row.
            let in_menu = widget
                .root()
                .and_then(|root| root.focus())
                .is_some_and(|focus| focus.ancestor(gtk::Popover::static_type()).is_some());
            if in_menu || (!keyboard && ui.suppress_row_hints.get()) {
                return false;
            }
            tooltip.set_text(Some(&text(&ui)));
            true
        });
    }

    fn row_button(
        self: &Rc<Self>,
        icon: &str,
        label: impl Into<String>,
        shortcut: &str,
    ) -> gtk::Button {
        let button = action_button(icon);
        let label = label.into();
        set_button_accessibility(&button, &label, shortcut);
        self.row_tooltip(&button, move |_| label.clone());
        button
    }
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
        return super::thumbnail::icon(path).upcast();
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
        let owner_on_close = Rc::downgrade(&ui);
        let popover = gtk::Popover::new();
        popover.set_parent(&parent);
        // Keep both lines of the filename readable whether GTK puts the
        // menu above or below the row. Retain the pointer's horizontal aim.
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, 0, 1, parent.height())));
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let action = |label: &str| {
            let button = gtk::Button::with_label(label);
            // A traditional scrollbar takes space from the label.
            if let Some(text) = button.child().and_downcast::<gtk::Label>() {
                text.set_wrap(true);
                text.set_justify(gtk::Justification::Center);
            }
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
            let copy = text_copy(
                ui.model
                    .borrow()
                    .items()
                    .iter()
                    .filter(|item| selected.contains(&item.id)),
            )
            .map_or_else(|| tr("copy_files"), |c| c.action);
            drop(selected);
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
            let reveal = tr(if row.managed {
                "reveal_saved"
            } else {
                "reveal"
            });
            action(reveal).connect_clicked(move |_| owner.reveal_path(&item));
            let copy = action(if !row.managed {
                tr(if row.path.is_dir() {
                    "copy_folder"
                } else {
                    "copy_file"
                })
            } else if let Some(text) = text_copy(std::iter::once(&row)) {
                text.action
            } else if row.mime_type.as_deref() == Some("image/png") {
                tr("copy_image")
            } else {
                tr("copy_content")
            });
            copy.set_sensitive(exists);
            let owner = ui.clone();
            copy.connect_clicked(move |_| owner.copy_selected());
            if !row.managed {
                let path = action(tr("copy_path"));
                path.set_sensitive(exists);
                let owner = ui.clone();
                let item = row.clone();
                path.connect_clicked(move |button| {
                    if item.is_available() {
                        button.clipboard().set_text(&item.path.to_string_lossy());
                        owner.show_copy_result(tr("path_copied"));
                    } else {
                        owner.report_missing(&item.path);
                    }
                });
            }
            if row.shortcut_uri().is_none()
                && let Some(source) = row.source_uri.clone()
            {
                let source_button = action(tr("copy_source"));
                source_button.set_tooltip_text(Some(&source));
                let owner = ui.clone();
                source_button.connect_clicked(move |_| {
                    if let Some(display) = gdk::Display::default() {
                        display.clipboard().set_text(&source);
                        owner.show_copy_result(tr("source_copied"));
                    }
                });
            }
            action(tr("remove_item")).connect_clicked(move |_| ui.remove_item(id));
        }
        // Keep the full menu when there is room. On a short display GTK
        // can offer less space on either side of the row than five actions
        // need. A fixed-height menu would close as soon as it opened.
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .child(&menu)
            .build();
        popover.set_child(Some(&scroll));
        let anchor = anchor.clone();
        popover.connect_closed(move |popover| {
            if let Some(ui) = owner_on_close.upgrade() {
                ui.suppress_row_hints.set(true);
            }
            // Returning through normal list navigation selects only the
            // focused row. Restore focus before removing the focused menu.
            if let Some(row) = anchor.upgrade()
                && row.root().is_some()
            {
                row.grab_focus();
            }
            // GTK can close a constrained popup from its own layout pass.
            // It still consults the popover after emitting `closed`.
            let keep_alive = popover.clone();
            popover.unparent();
            glib::idle_add_local_once(move || drop(keep_alive));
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
