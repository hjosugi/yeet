//! Outgoing drags own their providers and the IDs to remove on success.
//! They can outlive the rows that started them.

use super::Ui;
#[cfg(not(target_os = "windows"))]
use super::plain_text;
#[cfg(not(target_os = "windows"))]
use super::rows::{item_icon, preview_title};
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
use yeet::i18n::tr;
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
fn file_list(items: &[&ShelfItem]) -> gdk::ContentProvider {
    let files: Vec<_> = items
        .iter()
        .map(|item| gio::File::for_path(&item.path))
        .collect();
    gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value())
}

#[cfg(not(target_os = "windows"))]
pub(super) fn cancel_drag(drag: &gdk::Drag) {
    // Cancelling just GtkDragSource leaves the X11 grab alive. GDK must
    // send Leave so releasing the mouse cannot commit the drop.
    drag.emit_by_name::<()>("cancel", &[&gdk::DragCancelReason::UserCancelled]);
}

#[cfg(not(target_os = "windows"))]
pub(super) fn text_content(bytes: &glib::Bytes) -> gdk::ContentProvider {
    // Avoid deriving UTF8_STRING from a file URI or escaping Unicode in
    // text/plain. Give previews and shelf rows the same exact text bytes.
    let mut providers: Vec<_> = plain_text::PLAIN_TEXT_FORMATS
        .iter()
        .map(|mime| gdk::ContentProvider::for_bytes(mime, bytes))
        .collect();
    if let Ok(text) = std::str::from_utf8(bytes.as_ref()) {
        providers.push(gdk::ContentProvider::for_value(&text.to_value()));
    }
    gdk::ContentProvider::new_union(&providers)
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
        providers.push(file_list(items));
    }
    if let Some(payload) = payload
        && (items.len() == 1 || joined_text)
    {
        let bytes = glib::Bytes::from_owned(payload.bytes);
        if payload.mime_type == plain_text::PLAIN {
            providers.push(text_content(&bytes));
        } else {
            providers.push(gdk::ContentProvider::for_bytes(&payload.mime_type, &bytes));
            if payload.mime_type.starts_with("text/")
                && let Ok(text) = std::str::from_utf8(bytes.as_ref())
            {
                providers.push(gdk::ContentProvider::for_value(&text.to_value()));
            } else if payload.mime_type.starts_with("image/")
                && let Ok(texture) = super::image::decode(&bytes)
            {
                providers.push(gdk::ContentProvider::for_value(&texture.to_value()));
            }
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
        Ok(true) => ui.finish_drop(&ids),
        Ok(false) => {}
        Err(error) => eprintln!("yeet: drag failed: {error}"),
    }
}

#[cfg(not(target_os = "windows"))]
#[derive(Default)]
struct ActiveDrag {
    ids: RefCell<Vec<Uuid>>,
    cancelled: Cell<bool>,
    mixed: Cell<bool>,
}

#[cfg(not(target_os = "windows"))]
impl ActiveDrag {
    fn begin(&self, items: &[&ShelfItem]) {
        self.cancelled.set(false);
        self.mixed.set(mixed_files(items));
        *self.ids.borrow_mut() = items.iter().map(|item| item.id).collect();
    }

    fn preview(&self, ui: &Ui, drag: &gdk::Drag) {
        let ids = self.ids.borrow();
        let Some(index) = ids.first().and_then(|&id| ui.item_index(id)) else {
            return;
        };
        let model = ui.model.borrow();
        let items = model.items();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.add_css_class("drag-preview");
        content.append(&item_icon(&items[index].path));
        let title = if self.mixed.get() {
            tr("drag_as_files").to_owned()
        } else {
            preview_title(items, index)
        };
        let label = gtk::Label::new(Some(&title));
        label.set_max_width_chars(20);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        content.append(&label);
        if ids.len() > 1 {
            let total = tr("drag_count").replace("{count}", &ids.len().to_string());
            let count = gtk::Label::new(Some(&total));
            count.add_css_class("drag-count");
            content.append(&count);
        }
        gtk::DragIcon::for_drag(drag).set_child(Some(&content));
    }

    fn finish(&self, ui: &Rc<Ui>, drag: &gdk::Drag, delete_data: bool) {
        let selected_action = drag.selected_action();
        let selected_effect = if selected_action.contains(gdk::DragAction::MOVE) {
            DropEffect::Move
        } else if selected_action.contains(gdk::DragAction::COPY) {
            DropEffect::Copy
        } else {
            DropEffect::None
        };
        let completion =
            DragCompletion::from_backend(self.cancelled.get(), selected_effect, delete_data);
        let ids = self.ids.take();
        if completion.accepted() {
            ui.finish_drop(&ids.into_iter().collect());
        }
    }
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
    let active = Rc::new(ActiveDrag::default());

    {
        let ui = ui.clone();
        let active = active.clone();
        source.connect_prepare(move |source, _, _| {
            // A new drag takes ownership of XdndSelection. Finish an
            // unanswered request before GTK reuses this controller.
            #[cfg(target_os = "linux")]
            if let Some(previous) = ui.pending_x11_drop.take() {
                previous.cancel();
            }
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
            active.begin(&items);
            Some(drag_content(&items))
        });
    }
    {
        let active = active.clone();
        let ui = Rc::downgrade(ui);
        source.connect_drag_cancel(move |_, _, reason| {
            active.cancelled.set(true);
            if reason != gdk::DragCancelReason::UserCancelled
                && active.mixed.get()
                && let Some(ui) = ui.upgrade()
            {
                ui.show_notice(tr("mixed_files"));
            }
            false
        });
    }
    {
        let active = active.clone();
        let ui = ui.clone();
        source.connect_drag_begin(move |_source, drag| {
            ui.current_drag.set(Some(drag));
            ui.drag_active.set(true);
            #[cfg(target_os = "linux")]
            if crate::platform::shelf_backend() == crate::platform::ShelfBackend::X11 {
                X11Drop {
                    source: _source.downgrade(),
                    active: active.clone(),
                }
                .watch(&ui, drag);
            }
            active.preview(&ui, drag);
        });
    }
    {
        let ui = ui.clone();
        source.connect_drag_end(move |_, drag, delete_data| {
            ui.current_drag.set(None);
            ui.drag_active.set(false);
            #[cfg(target_os = "linux")]
            ui.pending_x11_drop.take();
            active.finish(&ui, drag, delete_data);
        });
    }
    widget.add_controller(source);
}

#[cfg(target_os = "linux")]
pub(super) struct X11Drop {
    source: glib::WeakRef<gtk::DragSource>,
    active: Rc<ActiveDrag>,
}

#[cfg(target_os = "linux")]
impl X11Drop {
    // A Wayland target can reject a drop after XWayland accepted the pointer
    // and never send XdndFinished. Release the preview and edge at mouse-up,
    // leaving the provider alive for slow readers until we see another drag.
    fn watch(self, ui: &Rc<Ui>, drag: &gdk::Drag) {
        let ui = Rc::downgrade(ui);
        let mixed = self.active.mixed.get();
        let pending = Cell::new(Some(self));
        drag.connect_drop_performed(move |drag| {
            if let Some(surface) = drag.drag_surface() {
                surface.hide();
            }
            if let Some(ui) = ui.upgrade() {
                ui.drag_active.set(false);
                ui.pending_x11_drop.replace(pending.take());
                if mixed {
                    ui.show_notice(tr("mixed_files"));
                }
            }
        });
    }

    fn cancel(self) {
        self.active.cancelled.set(true);
        if let Some(source) = self.source.upgrade() {
            source.drag_cancel();
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn watch_x11_drops(ui: &Rc<Ui>) {
    let weak = Rc::downgrade(ui);
    crate::platform::watch_x11_drops(move || {
        if let Some(ui) = weak.upgrade()
            && let Some(pending) = ui.pending_x11_drop.borrow().as_ref()
        {
            pending.active.cancelled.set(true);
        }
    });
}

#[derive(Debug, Eq, PartialEq)]
struct MimePayload {
    mime_type: String,
    bytes: Vec<u8>,
}

pub(super) fn offers_text(item: &ShelfItem) -> bool {
    item.shortcut_uri().is_some() || snippet_mime_type(item) == Some("text/plain")
}

pub(super) struct TextCopy {
    pub(super) action: &'static str,
    result: &'static str,
    hint: &'static str,
}

// The menu, count and drag hints must describe the same payload. An
// image with attribution still counts as a file, even next to its link.
#[derive(Default)]
pub(super) struct SelectionContent {
    passages: usize,
    links: usize,
    files: bool,
}

impl SelectionContent {
    pub(super) fn include(&mut self, item: &ShelfItem) {
        if item.shortcut_uri().is_some() {
            self.links += 1;
        } else if offers_text(item) {
            self.passages += 1;
        } else {
            self.files = true;
        }
    }

    pub(super) fn mixed_files(&self) -> bool {
        self.files && (self.passages > 0 || self.links > 0)
    }

    pub(super) fn hint(&self) -> Option<&'static str> {
        if self.mixed_files() {
            Some(tr("mixed_files"))
        } else {
            self.text_copy().map(|copy| copy.hint)
        }
    }

    fn text_copy(&self) -> Option<TextCopy> {
        if self.files {
            return None;
        }
        let (action, result, hint) = match (self.passages, self.links) {
            (0, 0) => return None,
            (0, 1) => ("copy_link", "link_copied", "copy_link_hint"),
            (0, _) => ("copy_links", "links_copied", "copy_links"),
            (1, 0) => ("copy_text", "text_copied", "copy_passage_hint"),
            (_, 0) => ("copy_passages", "text_copied", "copy_passages"),
            _ => ("copy_text_links", "text_links_copied", "copy_to_body"),
        };
        Some(TextCopy {
            action: tr(action),
            result: tr(result),
            hint: tr(hint),
        })
    }
}

impl<'a> FromIterator<&'a ShelfItem> for SelectionContent {
    fn from_iter<I: IntoIterator<Item = &'a ShelfItem>>(items: I) -> Self {
        let mut selection = Self::default();
        for item in items {
            selection.include(item);
        }
        selection
    }
}

pub(super) fn text_copy<'a>(items: impl Iterator<Item = &'a ShelfItem>) -> Option<TextCopy> {
    items.collect::<SelectionContent>().text_copy()
}

fn mixed_files(items: &[&ShelfItem]) -> bool {
    items
        .iter()
        .copied()
        .collect::<SelectionContent>()
        .mixed_files()
}

pub(super) fn drag_hint<'a>(items: impl Iterator<Item = &'a ShelfItem>) -> String {
    let mut pinned = false;
    let mut content = SelectionContent::default();
    let mut paths_only = true;
    for item in items {
        pinned |= item.pinned;
        paths_only &= !item.managed;
        content.include(item);
    }
    let mut lines = Vec::new();
    if content.mixed_files() {
        lines.push(tr("drag_as_files"));
    } else if let Some(hint) = content.hint() {
        lines.push(hint);
        lines.push(tr("drag_attachment_hint"));
    } else if paths_only && content.files {
        lines.push(tr("copy_path_hint"));
    }
    if pinned {
        lines.push(tr("drag_pinned"));
    } else if cfg!(target_os = "linux") {
        lines.push(tr("drag_copy"));
    }
    lines.push(tr("drag_result"));
    lines.join("\n")
}

/// Offer plain text for a group only when every item is a text selection
/// or a URL. Files and images must never be read as snippets of text.
fn selection_payload(items: &[&ShelfItem]) -> std::io::Result<Option<MimePayload>> {
    if let [item] = items {
        return snippet_drag_payload(item);
    }
    if items.is_empty() || !items.iter().all(|item| offers_text(item)) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if index != 0 {
            bytes.push(b'\n');
        }
        if let Some(uri) = item.shortcut_uri() {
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

// A mixed selection is a file transfer. A text editor or mail composer must
// never receive Yeet's private storage paths as a plain-text alternative.
fn clipboard_paths(items: &[&ShelfItem]) -> Option<String> {
    items.iter().all(|item| !item.managed).then(|| {
        items
            .iter()
            .map(|item| item.path.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[cfg(not(target_os = "windows"))]
fn clipboard_files(items: &[&ShelfItem]) -> gdk::ContentProvider {
    if let Some(text) = clipboard_paths(items) {
        return gdk::ContentProvider::new_union(&[
            file_list(items),
            gdk::ContentProvider::for_value(&text.to_value()),
        ]);
    }
    // GDK automatically serializes a typed FileList as text/plain on
    // Wayland. Offer the file URIs explicitly to avoid that conversion.
    let mut uris = String::new();
    for item in items {
        uris.push_str(&gio::File::for_path(&item.path).uri());
        uris.push_str("\r\n");
    }
    gdk::ContentProvider::for_bytes("text/uri-list", &glib::Bytes::from_owned(uris))
}

// Report what actually reached the clipboard. An image that cannot be
// decoded may still be shared as a file.
pub(super) fn copy_items(items: &[&ShelfItem], clipboard: &gdk::Clipboard) -> Option<&'static str> {
    if let Some(message) = copy_snippets(items, clipboard) {
        return Some(message);
    }
    if !copy_files(items, clipboard) {
        return None;
    }
    Some(if mixed_files(items) {
        tr("copied_as_files")
    } else if let [item] = items {
        if item.managed {
            tr("file_copied")
        } else {
            tr("file_and_path_copied")
        }
    } else {
        tr("files_copied")
    })
}

fn copy_files(items: &[&ShelfItem], clipboard: &gdk::Clipboard) -> bool {
    // Explorer pastes CF_HDROP, which GTK's clipboard does not offer.
    #[cfg(target_os = "windows")]
    let result = {
        let _ = clipboard;
        let paths: Vec<_> = items.iter().map(|item| item.path.clone()).collect();
        crate::platform::win32_dnd::copy_to_clipboard(&paths, clipboard_paths(items).as_deref())
    };
    #[cfg(not(target_os = "windows"))]
    let result = clipboard.set_content(Some(&clipboard_files(items)));
    if let Err(error) = result {
        eprintln!("yeet: copy failed: {error}");
        return false;
    }
    true
}

fn copy_snippets(items: &[&ShelfItem], clipboard: &gdk::Clipboard) -> Option<&'static str> {
    let payload = selection_payload(items).ok()??;
    if payload.mime_type.starts_with("text/")
        && let Ok(text) = std::str::from_utf8(&payload.bytes)
    {
        clipboard.set_text(text);
        return Some(
            text_copy(items.iter().copied()).map_or_else(|| tr("text_copied"), |c| c.result),
        );
    }
    if payload.mime_type.starts_with("image/")
        && let Ok(texture) = super::image::decode(&glib::Bytes::from_owned(payload.bytes))
    {
        clipboard.set_texture(&texture);
        return Some(tr("image_copied"));
    }
    None
}

fn snippet_drag_payload(item: &ShelfItem) -> std::io::Result<Option<MimePayload>> {
    if let Some(uri) = item.shortcut_uri() {
        return Ok(Some(MimePayload {
            mime_type: "text/plain".into(),
            bytes: uri.as_bytes().to_vec(),
        }));
    }
    let Some(mime_type) = snippet_mime_type(item) else {
        return Ok(None);
    };
    Ok(Some(MimePayload {
        mime_type: mime_type.to_owned(),
        bytes: fs::read(&item.path)?,
    }))
}

fn snippet_mime_type(item: &ShelfItem) -> Option<&str> {
    if !item.managed {
        return None;
    }
    if item.mime_type.is_some() {
        return item.mime_type.as_deref();
    }
    // Legacy snippets predate the persisted MIME type.
    let extension = item.path.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("txt") {
        Some("text/plain")
    } else if extension.eq_ignore_ascii_case("png") {
        Some("image/png")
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
    fn copy_labels_describe_the_payload_even_with_an_image_from_the_same_page() {
        let dir = tempfile::tempdir().unwrap();
        let mut shelf = yeet::model::ShelfModel::empty(dir.path().join("shelf.json"));
        let address = "https://example.org/programme?day=sat&lang=ja";
        shelf
            .add_png(b"picture", (1, 1), Some(address.into()), true)
            .unwrap();
        shelf.add_remote_uri("https://example.org/").unwrap();
        shelf
            .add_browser_link(address, Some("Workshop programme"), true)
            .unwrap();
        shelf.add_text("Registration opens at 2 pm.").unwrap();
        let items = shelf.items();
        for (selection, action, result) in [
            (&items[..1], "copy_text", "text_copied"),
            (&items[1..2], "copy_link", "link_copied"),
            (&items[1..3], "copy_links", "links_copied"),
            (&items[..2], "copy_text_links", "text_links_copied"),
            (&items[..3], "copy_text_links", "text_links_copied"),
        ] {
            let labels = text_copy(selection.iter()).unwrap();
            assert_eq!((labels.action, labels.result), (tr(action), tr(result)));
        }
        assert!(text_copy(items.iter()).is_none());
        assert!(text_copy(items[..0].iter()).is_none());
        let payload = selection_payload(&[&items[0], &items[1]]).unwrap().unwrap();
        assert_eq!(
            payload.bytes,
            format!("Registration opens at 2 pm.\n{address}").as_bytes()
        );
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
        let selection_hint =
            |rows: &[&ShelfItem]| rows.iter().copied().collect::<SelectionContent>().hint();
        assert_eq!(selection_hint(&items[..1]), Some(tr("copy_passage_hint")));
        assert_eq!(selection_hint(&items[1..2]), Some(tr("copy_link_hint")));
        let passages = [items[0], items[2]];
        assert_eq!(selection_hint(&passages), Some(tr("copy_passages")));
        assert_eq!(
            text_copy(passages.into_iter()).unwrap().action,
            tr("copy_passages")
        );
        assert_eq!(selection_hint(&items), Some(tr("copy_to_body")));
        assert_eq!(
            selection_hint(&[items[1], &ordinary]),
            Some(tr("mixed_files"))
        );
        assert_eq!(selection_hint(&[&ordinary]), None);
        assert_eq!(selection_hint(&[]), None);
        assert!(selection_payload(&[items[0], &ordinary]).unwrap().is_none());
        assert!(selection_payload(&[]).unwrap().is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn text_drag_writes_the_selection_in_every_plain_text_format() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = yeet::model::ShelfModel::empty(dir.path().join("shelf.json"));
        let address = "https://example.org/search?q=tea";
        let note = "Selected text from Firefox\n\n明日の打ち合わせ – café 🍵";
        model.add_remote_uri(address).unwrap();
        model.add_text(note).unwrap();
        let items = model.items().iter().collect::<Vec<_>>();
        let joined = format!("{note}\n{address}");
        let context = glib::MainContext::new();
        for (selection, expected) in [
            (&items[..1], note),
            (&items[1..], address),
            (&items[..], joined.as_str()),
        ] {
            let provider = drag_content(selection);
            let formats = provider.formats();
            assert_eq!(
                formats.contains_type(gdk::FileList::static_type()),
                selection.len() == 1,
                "single notes and links can still be saved as files"
            );
            let text = provider.value(String::static_type()).unwrap();
            assert_eq!(text.get::<String>().unwrap(), expected);
            for mime in [
                "text/plain",
                "text/plain;charset=utf-8",
                "text/plain; charset=utf-8",
            ] {
                let out = gio::MemoryOutputStream::new_resizable();
                context
                    .block_on(provider.write_mime_type_future(mime, &out, glib::Priority::DEFAULT))
                    .unwrap_or_else(|error| panic!("{mime}: {error}"));
                out.close(gio::Cancellable::NONE).unwrap();
                assert_eq!(out.steal_as_bytes().as_ref(), expected.as_bytes(), "{mime}");
            }
        }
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
    fn only_user_files_can_offer_paths_as_clipboard_text_in_shelf_order() {
        let [a, b, image, link] = [
            ("first.txt", false),
            ("second.txt", false),
            ("private.png", true),
            ("private.url", true),
        ]
        .map(|(path, managed)| {
            serde_json::from_value(serde_json::json!({"path":path, "managed":managed})).unwrap()
        });
        assert_eq!(
            clipboard_paths(&[&a, &b]).as_deref(),
            Some("first.txt\nsecond.txt")
        );
        for group in [[&a, &image], [&image, &link], [&link, &b], [&image, &image]] {
            assert_eq!(clipboard_paths(&group), None);
            #[cfg(not(target_os = "windows"))]
            {
                let formats = clipboard_files(&group)
                    .formats()
                    .union_serialize_mime_types();
                assert!(formats.contain_mime_type("text/uri-list"));
                assert!(
                    !formats
                        .mime_types()
                        .iter()
                        .any(|mime| mime.starts_with("text/plain")),
                    "{formats:?}"
                );
            }
        }
    }

    #[test]
    fn an_image_source_is_never_the_payload_or_part_of_a_text_group() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("shelf.json");
        let mut model = yeet::model::ShelfModel::empty(state.clone());
        let png = include_bytes!("../../assets/icons/yeet-16.png");
        let address = "https://example.org/search";
        model.add_remote_uri(address).unwrap();
        model
            .add_png(png, (16, 16), Some(address.into()), true)
            .unwrap();
        let restored = yeet::model::ShelfModel::load(state).unwrap();
        let [image, link] = restored.items() else {
            panic!("expected both the picture and the link");
        };
        let payload = selection_payload(&[image]).unwrap().unwrap();
        assert_eq!(payload.mime_type, "image/png");
        assert_eq!(payload.bytes, png);

        #[cfg(not(target_os = "windows"))]
        // Mail clients can choose the file list even when image/png is available.
        for items in [vec![image], vec![image, link], vec![link, image]] {
            let provider = drag_content(&items);
            assert!(!provider.formats().contains_type(String::static_type()));
            assert_eq!(
                provider.formats().contain_mime_type("image/png"),
                items.len() == 1
            );
            let files = provider
                .value(gdk::FileList::static_type())
                .unwrap()
                .get::<gdk::FileList>()
                .unwrap()
                .files();
            assert_eq!(files.len(), items.len());
            for (file, item) in files.iter().zip(items) {
                assert_eq!(file.path().as_deref(), Some(item.path.as_path()));
            }
        }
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
