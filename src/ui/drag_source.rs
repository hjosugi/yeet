//! Outgoing drags own their providers and the IDs to remove on success.
//! They can outlive the rows that started them.

use super::Ui;
#[cfg(not(target_os = "windows"))]
use super::rows::item_icon;
use gtk::{gdk, prelude::*};
#[cfg(not(target_os = "windows"))]
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::rc::Rc;
use uuid::Uuid;
use yeet::drag::DragOffer;
#[cfg(not(target_os = "windows"))]
use yeet::drag::{DragCompletion, DropEffect};
use yeet::model::ShelfItem;

fn drag_request<'a>(
    items: &'a [ShelfItem],
    selected: &HashSet<Uuid>,
    source_id: Option<Uuid>,
    allow_move: bool,
) -> (Vec<&'a ShelfItem>, DragOffer) {
    let requested: Vec<_> = match source_id {
        None => items.iter().collect(),
        Some(id) if selected.contains(&id) => items
            .iter()
            .filter(|item| selected.contains(&item.id))
            .collect(),
        Some(id) => items
            .iter()
            .find(|item| item.id == id)
            .into_iter()
            .collect(),
    };
    // A pinned original can go missing between pressing and dragging.
    // Excluding it from the payload must not turn a promised copy into a move.
    let offer = DragOffer::for_items(requested.iter().map(|item| item.pinned), allow_move);
    (requested, offer)
}

#[cfg(not(target_os = "windows"))]
fn drag_content(items: &[&ShelfItem]) -> gdk::ContentProvider {
    let payload = selection_payload(items).ok().flatten();
    let mut providers = Vec::new();
    // Firefox inserts the whole plain-text payload once per advertised
    // file URI. A group of snippets is one text selection on Linux. Files
    // can save that selection directly as a text document.
    let joined_text = cfg!(target_os = "linux") && items.len() > 1 && payload.is_some();
    if !joined_text {
        let files: Vec<_> = items
            .iter()
            .map(|item| gio::File::for_path(&item.path))
            .collect();
        let file_list = gdk::FileList::from_array(&files);
        providers.push(gdk::ContentProvider::for_value(&file_list.to_value()));
    }
    if let Some(payload) = payload
        && (items.len() == 1 || joined_text)
    {
        let bytes = glib::Bytes::from_owned(payload.bytes);
        providers.push(gdk::ContentProvider::for_bytes(&payload.mime_type, &bytes));
        if payload.mime_type.starts_with("text/")
            && let Ok(text) = std::str::from_utf8(bytes.as_ref())
        {
            providers.push(gdk::ContentProvider::for_value(&text.to_value()));
        } else if payload.mime_type.starts_with("image/")
            && let Ok(texture) = gdk::Texture::from_bytes(&bytes)
        {
            providers.push(gdk::ContentProvider::for_value(&texture.to_value()));
        }
    }
    gdk::ContentProvider::new_union(&providers)
}

/// GTK's Win32 drag offers nothing other applications can read, so on Windows
/// the gesture starts a native drag instead of a `gtk::DragSource`.
#[cfg(target_os = "windows")]
pub(super) fn add_drag_source(
    widget: &impl IsA<gtk::Widget>,
    ui: &Rc<Ui>,
    source_id: Option<Uuid>,
) {
    let gesture = gtk::GestureDrag::new();
    let ui = ui.clone();
    gesture.connect_drag_update(move |gesture, x, y| {
        let Some(widget) = gesture.widget() else {
            return;
        };
        if !widget.drag_check_threshold(0, 0, x as i32, y as i32) {
            return;
        }
        gesture.set_state(gtk::EventSequenceState::Claimed);
        // The native drag loop takes the button release.
        gesture.reset();
        let ui = ui.clone();
        // Outside the event handler, because the drag runs its own loop.
        glib::idle_add_local_once(move || drag_out(&ui, source_id));
    });
    widget.add_controller(gesture);
}

#[cfg(target_os = "windows")]
fn drag_out(ui: &Rc<Ui>, source_id: Option<Uuid>) {
    if ui.drag_active.get() {
        return;
    }
    let unselected = source_id.filter(|id| !ui.selected.borrow().contains(id));
    if let Some(index) = unselected.and_then(|id| ui.item_index(id)) {
        ui.focus_row(index, false);
    }
    let (ids, paths, text, offer) = {
        let model = ui.model.borrow();
        // As with its own files, Explorer chooses between copy and move.
        let (requested, offer) =
            drag_request(model.items(), &ui.selected.borrow(), source_id, true);
        let items = ui.available_items(requested);
        if items.is_empty() {
            return;
        }
        let text = (items.len() == 1)
            .then(|| selection_payload(&items).ok().flatten())
            .flatten()
            .filter(|payload| payload.mime_type.starts_with("text/"))
            .and_then(|payload| String::from_utf8(payload.bytes).ok());
        let ids: HashSet<_> = items.iter().map(|item| item.id).collect();
        let paths: Vec<_> = items.iter().map(|item| item.path.clone()).collect();
        (ids, paths, text, offer)
    };
    ui.drag_active.set(true);
    let taken = crate::platform::win32_dnd::drag_out(
        ui.shelf.upcast_ref(),
        &paths,
        text.as_deref(),
        offer == DragOffer::CopyAndMove,
    );
    ui.drag_active.set(false);
    match taken {
        Ok(true) => ui.detach(|item| !item.pinned && ids.contains(&item.id)),
        Ok(false) => {}
        Err(error) => eprintln!("yeet: drag failed: {error}"),
    }
    ui.refresh();
    ui.hide_after_removal();
}

#[cfg(not(target_os = "windows"))]
pub(super) fn add_drag_source(
    widget: &impl IsA<gtk::Widget>,
    ui: &Rc<Ui>,
    source_id: Option<Uuid>,
) {
    let source = gtk::DragSource::builder()
        .actions(gdk::DragAction::COPY)
        .build();
    let cancelled = Rc::new(Cell::new(false));
    let active_ids = Rc::new(RefCell::new(Vec::<Uuid>::new()));

    {
        let ui = ui.clone();
        let cancelled = cancelled.clone();
        let active_ids = active_ids.clone();
        source.connect_prepare(move |source, _, _| {
            cancelled.set(false);
            let unselected = source_id.filter(|id| !ui.selected.borrow().contains(id));
            if let Some(index) = unselected.and_then(|id| ui.item_index(id)) {
                ui.focus_row(index, false);
            }
            // Files can choose MOVE based on whether it already knows the
            // source folder. Only let it make that choice on an explicit Shift drag.
            let allow_move = !cfg!(target_os = "linux")
                || source
                    .current_event_state()
                    .contains(gdk::ModifierType::SHIFT_MASK);
            let model = ui.model.borrow();
            let (requested, offer) =
                drag_request(model.items(), &ui.selected.borrow(), source_id, allow_move);
            let items = ui.available_items(requested);
            if items.is_empty() {
                return None;
            }
            source.set_actions(match offer {
                DragOffer::CopyOnly => gdk::DragAction::COPY,
                DragOffer::CopyAndMove => gdk::DragAction::COPY | gdk::DragAction::MOVE,
            });
            *active_ids.borrow_mut() = items.iter().map(|item| item.id).collect();
            ui.drag_active.set(true);
            Some(drag_content(&items))
        });
    }
    {
        let cancelled = cancelled.clone();
        source.connect_drag_cancel(move |_, _, _| {
            cancelled.set(true);
            false
        });
    }
    {
        let active_ids = active_ids.clone();
        let ui = ui.clone();
        source.connect_drag_begin(move |_, drag| {
            let ids = active_ids.borrow();
            let model = ui.model.borrow();
            let Some(first) = model
                .items()
                .iter()
                .find(|item| Some(&item.id) == ids.first())
            else {
                return;
            };
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            content.add_css_class("drag-preview");
            content.append(&item_icon(&first.path));
            let label = gtk::Label::new(Some(&first.display_name()));
            label.set_max_width_chars(20);
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            content.append(&label);
            if ids.len() > 1 {
                let count = gtk::Label::new(Some(&ids.len().to_string()));
                count.add_css_class("drag-count");
                content.append(&count);
            }
            gtk::DragIcon::for_drag(drag).set_child(Some(&content));
        });
    }
    {
        let ui = ui.clone();
        source.connect_drag_end(move |_, drag, delete_data| {
            ui.drag_active.set(false);
            let selected_action = drag.selected_action();
            let selected_effect = if selected_action.contains(gdk::DragAction::MOVE) {
                DropEffect::Move
            } else if selected_action.contains(gdk::DragAction::COPY) {
                DropEffect::Copy
            } else {
                DropEffect::None
            };
            let completion = DragCompletion::from_backend(
                cancelled.replace(false),
                selected_effect,
                delete_data,
            );
            let ids = active_ids.take();
            if completion.accepted() {
                let ids: HashSet<_> = ids.into_iter().collect();
                ui.detach(|item| !item.pinned && ids.contains(&item.id));
            }
            ui.refresh();
            ui.hide_after_removal();
        });
    }
    widget.add_controller(source);
}

#[derive(Debug, Eq, PartialEq)]
struct MimePayload {
    mime_type: String,
    bytes: Vec<u8>,
}

/// Offer plain text for a group only when every item is a text selection
/// or a URL. Files and images must never be read as snippets of text.
fn selection_payload(items: &[&ShelfItem]) -> std::io::Result<Option<MimePayload>> {
    if let [item] = items {
        return snippet_drag_payload(item);
    }
    if items.is_empty()
        || !items.iter().all(|item| {
            item.source_uri.is_some()
                || (item.managed && snippet_mime_type(item).as_deref() == Some("text/plain"))
        })
    {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if index != 0 {
            bytes.push(b'\n');
        }
        if let Some(uri) = &item.source_uri {
            bytes.extend_from_slice(uri.as_bytes());
        } else {
            bytes.extend(fs::read(&item.path)?);
        }
    }
    Ok(Some(MimePayload {
        mime_type: "text/plain".into(),
        bytes,
    }))
}

pub(super) fn copy_snippets(items: &[&ShelfItem], clipboard: &gdk::Clipboard) -> bool {
    let Ok(Some(payload)) = selection_payload(items) else {
        return false;
    };
    if payload.mime_type.starts_with("text/")
        && let Ok(text) = std::str::from_utf8(&payload.bytes)
    {
        clipboard.set_text(text);
        return true;
    }
    if payload.mime_type.starts_with("image/")
        && let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(payload.bytes))
    {
        clipboard.set_texture(&texture);
        return true;
    }
    false
}

fn snippet_drag_payload(item: &ShelfItem) -> std::io::Result<Option<MimePayload>> {
    if let Some(uri) = &item.source_uri {
        return Ok(Some(MimePayload {
            mime_type: "text/plain".into(),
            bytes: uri.as_bytes().to_vec(),
        }));
    }
    let Some(mime_type) = snippet_mime_type(item) else {
        return Ok(None);
    };
    Ok(Some(MimePayload {
        mime_type,
        bytes: fs::read(&item.path)?,
    }))
}

fn snippet_mime_type(item: &ShelfItem) -> Option<String> {
    if !item.managed {
        return None;
    }
    if item.mime_type.is_some() {
        return item.mime_type.clone();
    }
    // Legacy snippets predate the persisted MIME type.
    let extension = item.path.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("txt") {
        Some("text/plain".to_owned())
    } else if extension.eq_ignore_ascii_case("png") {
        Some("image/png".to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_uses_the_row_the_selection_or_the_stack_in_shelf_order() {
        let items: Vec<ShelfItem> = ["one", "two", "three"]
            .into_iter()
            .map(|path| serde_json::from_value(serde_json::json!({"path": path})).unwrap())
            .collect();
        let selected = HashSet::from([items[2].id, items[0].id]);
        assert_eq!(
            drag_request(&items, &selected, Some(items[2].id), false).0,
            [&items[0], &items[2]]
        );
        assert_eq!(
            drag_request(&items, &selected, Some(items[1].id), false).0,
            [&items[1]]
        );
        assert_eq!(
            drag_request(&items, &selected, None, false).0,
            items.iter().collect::<Vec<_>>()
        );
        assert!(
            drag_request(&items, &selected, Some(Uuid::new_v4()), false)
                .0
                .is_empty()
        );
    }

    #[test]
    fn shift_drag_with_an_unavailable_pin_still_copies_the_remaining_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut shelf = yeet::model::ShelfModel::in_memory();
        let paths = ["pin", "a", "b"].map(|name| dir.path().join(name));
        for path in &paths {
            fs::write(path, "original").unwrap();
        }
        shelf.add_paths(paths.clone()).unwrap();
        shelf.toggle_pinned(2).unwrap();
        fs::remove_file(&paths[0]).unwrap();
        let items = shelf.items();
        let selected = items.iter().map(|i| i.id).collect();
        for source in [None, Some(items[0].id)] {
            let (mut requested, offer) = drag_request(items, &selected, source, true);
            requested.retain(|item| item.is_available());
            assert_eq!(requested, [&items[0], &items[1]]);
            assert_eq!(offer, DragOffer::CopyOnly);
        }
        let (_, offer) = drag_request(items, &HashSet::new(), Some(items[0].id), true);
        assert_eq!(offer, DragOffer::CopyAndMove);
    }

    #[test]
    fn managed_text_drag_payload_preserves_its_mime_and_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("snippet.txt");
        fs::write(&path, "hello from Yeet").unwrap();
        let item = ShelfItem {
            id: Uuid::new_v4(),
            original: None,
            path,
            name: Some("hello from Yeet".to_owned()),
            pinned: false,
            managed: true,
            source_uri: None,
            mime_type: Some("text/plain".to_owned()),
        };

        let payload = snippet_drag_payload(&item).unwrap().unwrap();

        assert_eq!(payload.mime_type, "text/plain");
        assert_eq!(payload.bytes, b"hello from Yeet");
    }

    #[test]
    fn selected_text_and_urls_are_joined_in_shelf_order_without_exposing_paths() {
        let directory = tempfile::tempdir().unwrap();
        let mut model = yeet::model::ShelfModel::empty(directory.path().join("state.json"));
        model.add_text("second\n  café 🍵").unwrap();
        model.add_remote_uri("https://example.org/").unwrap();
        model.add_text("最初").unwrap();
        let items: Vec<_> = model.items().iter().collect();
        let text = selection_payload(&items).unwrap().unwrap();
        assert_eq!(text.mime_type, "text/plain");
        assert_eq!(
            text.bytes,
            "最初\nhttps://example.org/\nsecond\n  café 🍵".as_bytes()
        );
        let ordinary = serde_json::from_value(serde_json::json!({"path":"ordinary.txt"})).unwrap();
        assert!(selection_payload(&[items[0], &ordinary]).unwrap().is_none());
        assert!(selection_payload(&[]).unwrap().is_none());
    }

    #[test]
    fn urls_offer_the_address_as_text_instead_of_the_shortcut_path() {
        let address = "https://example.org/papers";
        let item = serde_json::from_value(serde_json::json!({
            "path": "private.url", "source_uri": address, "managed": true
        }))
        .unwrap();
        let payload = snippet_drag_payload(&item).unwrap().unwrap();
        assert_eq!(payload.mime_type, "text/plain");
        assert_eq!(payload.bytes, address.as_bytes());
    }

    #[test]
    fn legacy_managed_images_still_drag_as_png() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("snippet.png");
        fs::write(&path, b"png bytes").unwrap();
        let item = ShelfItem {
            id: Uuid::new_v4(),
            original: None,
            path,
            name: Some("Image snippet".to_owned()),
            pinned: false,
            managed: true,
            source_uri: None,
            mime_type: None,
        };

        let payload = snippet_drag_payload(&item).unwrap().unwrap();

        assert_eq!(payload.mime_type, "image/png");
        assert_eq!(payload.bytes, b"png bytes");
    }
}
