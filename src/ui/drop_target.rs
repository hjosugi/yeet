//! Shelf and edge strip drop handling. Do not request data until drop.

use super::Ui;
use gio::prelude::*;
use gtk::{gdk, prelude::*};
use std::path::PathBuf;
use std::rc::Rc;
use yeet::i18n::tr;
use yeet::model::{AddReport, ShelfModel};
use yeet::uri::{is_file_uri, is_web_uri};

// Firefox on Wayland can advertise both UTF-8 spellings but send no bytes
// for the first. Requesting a String from GTK loses the alternatives.
#[cfg(any(not(target_os = "windows"), test))]
const UTF8: &str = "text/plain;charset=utf-8";
#[cfg(any(not(target_os = "windows"), test))]
const SPACED_UTF8: &str = "text/plain; charset=utf-8";
#[cfg(any(not(target_os = "windows"), test))]
const PLAIN: &str = "text/plain";
#[cfg(any(not(target_os = "windows"), test))]
const PLAIN_TEXT_FORMATS: [&str; 3] = [UTF8, SPACED_UTF8, PLAIN];

#[cfg(not(target_os = "windows"))]
fn needs_text_fallback(drop: &gdk::Drop) -> bool {
    let formats = drop.formats();
    drop.actions().contains(gdk::DragAction::COPY)
        && !formats.contains_type(gdk::FileList::static_type())
        && !formats.contains_type(gdk::Texture::static_type())
        && !formats.contain_mime_type("text/uri-list")
        && (formats.contain_mime_type(SPACED_UTF8)
            || (formats.contain_mime_type(UTF8) && formats.contain_mime_type(PLAIN)))
}

#[cfg(any(not(target_os = "windows"), test))]
async fn read_drop_text(
    formats: impl IntoIterator<Item = &'static str>,
    mut open: impl AsyncFnMut(&'static str) -> Option<gio::InputStream>,
) -> Option<String> {
    for mime in formats {
        let Some(stream) = open(mime).await else {
            continue;
        };
        let buffer = gio::MemoryOutputStream::new_resizable();
        let flags =
            gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
        if buffer
            .splice_future(&stream, flags, glib::Priority::DEFAULT)
            .await
            .is_err()
        {
            continue;
        }
        let bytes = buffer.steal_as_bytes();
        if let Ok(text) = std::str::from_utf8(&bytes) {
            let text = text.trim_end_matches('\0');
            if !text.trim().is_empty() && !text.contains('\0') {
                return Some(text.to_owned());
            }
        }
    }
    None
}

/// GTK's Win32 drop target cannot read `CF_HDROP` or plain text, so the shelf
/// and the edge strips register Yeet's own.
#[cfg(target_os = "windows")]
pub(super) fn attach_drop_target(
    widget: &impl IsA<gtk::Window>,
    ui: &Rc<Ui>,
    reveal_on_enter: bool,
    monitor: Option<gdk::Monitor>,
) {
    use crate::platform::win32_dnd::{DropHandler, register_drop_target};

    let window: gtk::Window = widget.as_ref().clone();
    let weak = Rc::downgrade(ui);
    register_drop_target(
        &window,
        DropHandler {
            accepts: {
                let weak = weak.clone();
                Box::new(move || weak.upgrade().is_some_and(|ui| !ui.drag_active.get()))
            },
            enter: {
                let weak = weak.clone();
                let window = window.downgrade();
                let monitor = monitor.clone();
                Box::new(move || {
                    if let Some(window) = window.upgrade() {
                        window.add_css_class("drop-active");
                    }
                    if reveal_on_enter {
                        let weak = weak.clone();
                        let monitor = monitor.clone();
                        glib::idle_add_local_once(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.show(monitor.as_ref());
                            }
                        });
                    }
                })
            },
            leave: {
                let window = window.downgrade();
                Box::new(move || {
                    if let Some(window) = window.upgrade() {
                        window.remove_css_class("drop-active");
                    }
                })
            },
            drop: Box::new(move |incoming| {
                let weak = weak.clone();
                let monitor = monitor.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        receive_incoming(&ui, incoming, monitor.as_ref());
                    }
                });
            }),
        },
    );
}

/// Put what another application handed over on the shelf.
#[cfg(target_os = "windows")]
pub(super) fn receive_incoming(
    ui: &Rc<Ui>,
    incoming: crate::platform::win32_dnd::Incoming,
    monitor: Option<&gdk::Monitor>,
) -> bool {
    use crate::platform::win32_dnd::Incoming;

    let payload = match incoming {
        Incoming::Copies(staged) => return receive_copies(ui, staged, monitor),
        Incoming::Files(paths) => DropPayload {
            paths,
            ..Default::default()
        },
        Incoming::Link(link) if is_web_uri(&link) || is_file_uri(&link) => {
            let mut payload = DropPayload::default();
            payload.push_uri(&link);
            payload
        }
        Incoming::Link(text) | Incoming::Text(text) => {
            return receive_drop(ui, &text.to_value(), monitor);
        }
        Incoming::Image(bytes) => {
            return match gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) {
                Ok(texture) => receive_drop(ui, &texture.to_value(), monitor),
                Err(error) => {
                    eprintln!("yeet: image drop failed: {error}");
                    false
                }
            };
        }
    };
    let deduplicate_items = ui.settings.borrow().deduplicate_items;
    let result = add_drop_payload(&mut ui.model.borrow_mut(), payload, deduplicate_items);
    present_result(ui, result, monitor)
}

#[cfg(target_os = "windows")]
fn receive_copies(ui: &Rc<Ui>, staged: Vec<PathBuf>, monitor: Option<&gdk::Monitor>) -> bool {
    let mut report = AddReport::default();
    let mut result = Ok(());
    for path in &staged {
        match ui.model.borrow_mut().add_managed_copy(path) {
            Ok(added) => report.merge(added),
            Err(error) => result = Err(error),
        }
    }
    if let Some(staging) = staged.first().and_then(|path| path.parent()) {
        let _ = std::fs::remove_dir_all(staging);
    }
    present_result(ui, result.map(|()| report), monitor)
}

#[cfg(not(target_os = "windows"))]
pub(super) fn attach_drop_target(
    widget: &impl IsA<gtk::Widget>,
    ui: &Rc<Ui>,
    reveal_on_enter: bool,
    monitor: Option<gdk::Monitor>,
) {
    // Keep GTK's normal file, image and typed String conversions. Only one
    // controller may claim a given drop, including on the edge strip.
    let target = gtk::DropTarget::new(
        glib::Type::INVALID,
        gdk::DragAction::COPY | gdk::DragAction::MOVE,
    );
    target.set_types(&[
        gdk::FileList::static_type(),
        String::static_type(),
        gdk::Texture::static_type(),
    ]);
    // Dropping a row back onto this shelf must not acknowledge a handoff.
    // Otherwise duplicate detection keeps the existing row, then drag-end
    // immediately removes it. Apply the same rule on the edge strips.
    let shelf = ui.clone();
    target.connect_accept(move |target, drop| {
        !shelf.drag_active.get()
            && target.actions().intersects(drop.actions())
            && !needs_text_fallback(drop)
            && target.formats().is_some_and(|f| f.match_(&drop.formats()))
    });
    let text_target = gtk::DropTargetAsync::new(
        Some(gdk::ContentFormats::new(&PLAIN_TEXT_FORMATS)),
        gdk::DragAction::COPY,
    );
    let shelf = ui.clone();
    text_target
        .connect_accept(move |_, drop| !shelf.drag_active.get() && needs_text_fallback(drop));
    let enter = {
        let ui = ui.clone();
        let monitor = monitor.clone();
        move |widget: Option<gtk::Widget>| {
            if let Some(widget) = widget {
                widget.add_css_class("drop-active");
            }
            if reveal_on_enter {
                ui.show(monitor.as_ref());
            }
            gdk::DragAction::COPY
        }
    };
    let leave = |widget: Option<gtk::Widget>| {
        if let Some(widget) = widget {
            widget.remove_css_class("drop-active");
        }
    };
    {
        let enter = enter.clone();
        target.connect_enter(move |target, _, _| enter(target.widget()));
    }
    text_target.connect_drag_enter(move |target, _, _, _| enter(target.widget()));
    target.connect_leave(move |target| leave(target.widget()));
    text_target.connect_drag_leave(move |target, _| leave(target.widget()));
    {
        let ui = ui.clone();
        let monitor = monitor.clone();
        target.connect_drop(move |target, value, _, _| {
            leave(target.widget());
            receive_drop(&ui, value, monitor.as_ref())
        });
    }
    {
        let ui = ui.clone();
        text_target.connect_drop(move |target, drop, _, _| {
            leave(target.widget());
            let drop = drop.clone();
            let ui = ui.clone();
            let monitor = monitor.clone();
            glib::spawn_future_local(async move {
                let formats = drop.formats();
                let offered = PLAIN_TEXT_FORMATS
                    .into_iter()
                    .filter(|mime| formats.contain_mime_type(mime));
                let text = read_drop_text(offered, async |mime| {
                    drop.read_future(&[mime], glib::Priority::DEFAULT)
                        .await
                        .ok()
                        .map(|(stream, _)| stream)
                })
                .await;
                let accepted =
                    text.is_some_and(|text| receive_drop(&ui, &text.to_value(), monitor.as_ref()));
                drop.finish(if accepted {
                    gdk::DragAction::COPY
                } else {
                    gdk::DragAction::empty()
                });
            });
            true
        });
    }
    widget.add_controller(target);
    widget.add_controller(text_target);
}

pub(super) fn receive_drop(
    ui: &Rc<Ui>,
    value: &glib::Value,
    monitor: Option<&gdk::Monitor>,
) -> bool {
    let deduplicate_items = ui.settings.borrow().deduplicate_items;
    let result = if let Ok(files) = value.get::<gdk::FileList>() {
        let payload = DropPayload::from_files(files.files());
        add_drop_payload(&mut ui.model.borrow_mut(), payload, deduplicate_items)
    } else if let Ok(text) = value.get::<String>() {
        if let Some(payload) = DropPayload::from_uri_list(&text) {
            add_drop_payload(&mut ui.model.borrow_mut(), payload, deduplicate_items)
        } else {
            ui.model
                .borrow_mut()
                .add_text_report(&text, deduplicate_items)
        }
    } else if let Ok(texture) = value.get::<gdk::Texture>() {
        let path = match ui.model.borrow().managed_path("png") {
            Ok(path) => path,
            Err(error) => {
                eprintln!("yeet: {error}");
                return false;
            }
        };
        if let Err(error) = texture.save_to_png(&path) {
            eprintln!("yeet: image drop failed: {error}");
            return false;
        }
        ui.model
            .borrow_mut()
            .add_managed_path_with_mime(
                path,
                tr("image_snippet").to_owned(),
                Some("image/png".to_owned()),
            )
            .map(AddReport::for_added)
    } else {
        return false;
    };
    present_result(ui, result, monitor)
}

fn present_result(
    ui: &Rc<Ui>,
    result: std::io::Result<AddReport>,
    monitor: Option<&gdk::Monitor>,
) -> bool {
    match result {
        Ok(report) => {
            let accepted = report.added > 0 || !report.duplicate_ids.is_empty();
            ui.present_drop_report(report, monitor);
            accepted
        }
        Err(error) => {
            eprintln!("yeet: {error:#}");
            false
        }
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
struct DropPayload {
    paths: Vec<PathBuf>,
    remote_uris: Vec<String>,
    rejected: usize,
}

impl DropPayload {
    fn from_files(files: Vec<gio::File>) -> Self {
        let mut payload = Self::default();
        for file in files {
            // GTK resolves completed file promises to local paths. Browser HTTP(S)
            // references remain lightweight shortcuts; other remote schemes are
            // counted as rejected instead of being silently treated as local files.
            if let Some(path) = file.path() {
                payload.paths.push(path);
                continue;
            }
            payload.push_uri(file.uri().as_str());
        }
        payload
    }

    fn from_uri_list(text: &str) -> Option<Self> {
        let mut payload = Self::default();
        let mut found_uri = false;
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if !looks_like_uri(line) {
                return None;
            }
            found_uri = true;
            payload.push_uri(line);
        }
        found_uri.then_some(payload)
    }

    fn push_uri(&mut self, uri: &str) {
        if is_file_uri(uri) {
            if let Some(path) = gio::File::for_uri(uri).path() {
                self.paths.push(path);
            } else {
                self.rejected += 1;
            }
        } else if is_web_uri(uri) {
            self.remote_uris.push(uri.to_owned());
        } else {
            self.rejected += 1;
        }
    }
}

fn add_drop_payload(
    model: &mut ShelfModel,
    payload: DropPayload,
    deduplicate_items: bool,
) -> std::io::Result<AddReport> {
    let mut report = model.add_paths_report_with_deduplication(payload.paths, deduplicate_items)?;
    report.rejected += payload.rejected;
    for uri in payload.remote_uris {
        report.merge(model.add_remote_uri_report_with_deduplication(&uri, deduplicate_items)?);
    }
    Ok(report)
}

fn looks_like_uri(value: &str) -> bool {
    let Some((scheme, remainder)) = value.split_once(':') else {
        return false;
    };
    !remainder.is_empty()
        && !remainder.starts_with(char::is_whitespace)
        && !scheme.is_empty()
        && scheme.bytes().enumerate().all(|(index, byte)| match byte {
            b'a'..=b'z' | b'A'..=b'Z' => true,
            b'0'..=b'9' | b'+' | b'-' | b'.' => index > 0,
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(bytes: &[u8]) -> gio::InputStream {
        gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes)).upcast()
    }

    #[test]
    fn empty_firefox_format_falls_back_once_and_preserves_selection() {
        let text = "  明日の打ち合わせ – café 🍵\n\nsecond line\n";
        let mut requested = Vec::new();
        let result =
            glib::MainContext::new().block_on(read_drop_text(PLAIN_TEXT_FORMATS, async |mime| {
                requested.push(mime);
                match mime {
                    "text/plain;charset=utf-8" => Some(stream(b"")),
                    "text/plain; charset=utf-8" => Some(stream(text.as_bytes())),
                    _ => panic!("read past the first usable selection"),
                }
            }));
        assert_eq!(requested, [UTF8, SPACED_UTF8]);
        assert_eq!(result.as_deref(), Some(text));
    }

    #[test]
    fn failed_or_invalid_transfers_fall_back_to_plain_text() {
        let result =
            glib::MainContext::new().block_on(read_drop_text(PLAIN_TEXT_FORMATS, async |mime| {
                match mime {
                    UTF8 => None,
                    SPACED_UTF8 => Some(stream(&[0xff, 0xfe])),
                    _ => Some(stream(b"last choice\0")),
                }
            }));
        assert_eq!(result.as_deref(), Some("last choice"));
    }

    #[test]
    fn unusable_text_is_rejected_instead_of_confirming_an_empty_drop() {
        let result =
            glib::MainContext::new().block_on(read_drop_text(PLAIN_TEXT_FORMATS, async |mime| {
                match mime {
                    UTF8 => Some(stream(b"\0")),
                    SPACED_UTF8 => Some(stream(b"  \n\t")),
                    _ => Some(stream(b"a\0b")),
                }
            }));
        assert_eq!(result, None);
    }

    #[test]
    fn uri_list_keeps_multiple_files_directories_and_remote_urls() {
        let first = gio::File::for_path("/tmp/first file.txt").uri();
        let directory = gio::File::for_path("/tmp/a-directory").uri();
        let text = format!(
            "# text/uri-list comment\r\n{first}\r\n{directory}\r\nhttps://example.com/file.pdf\r\nftp://example.com/unsupported\r\n"
        );

        let payload = DropPayload::from_uri_list(&text).unwrap();

        assert_eq!(payload.paths.len(), 2);
        assert_eq!(payload.paths[0], PathBuf::from("/tmp/first file.txt"));
        assert_eq!(payload.paths[1], PathBuf::from("/tmp/a-directory"));
        assert_eq!(payload.remote_uris, vec!["https://example.com/file.pdf"]);
        assert_eq!(payload.rejected, 1);
    }

    #[test]
    fn ordinary_text_containing_a_url_remains_a_text_snippet() {
        assert!(DropPayload::from_uri_list("Download this:\nhttps://example.com/file").is_none());
        assert!(DropPayload::from_uri_list("Note: keep this selection").is_none());
    }

    #[test]
    fn file_like_browser_drop_preserves_remote_uri_without_fetching_it() {
        let payload =
            DropPayload::from_files(vec![gio::File::for_uri("https://example.com/archive.zip")]);

        assert!(payload.paths.is_empty());
        assert_eq!(payload.remote_uris, vec!["https://example.com/archive.zip"]);
        assert_eq!(payload.rejected, 0);
    }
}
