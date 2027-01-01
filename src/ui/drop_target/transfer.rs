//! Choose a single GTK drop reader before opening a stream. Some sources
//! advertise several representations but leave the first stream empty.

use gio::prelude::*;
use gtk::gdk;

// Firefox on Wayland can advertise both UTF-8 spellings but send no bytes
// for the first. Requesting a String from GTK loses the alternatives.
const UTF8: &str = "text/plain;charset=utf-8";
const SPACED_UTF8: &str = "text/plain; charset=utf-8";
const PLAIN: &str = "text/plain";
const PLAIN_TEXT_FORMATS: [&str; 3] = [UTF8, SPACED_UTF8, PLAIN];
pub(super) const MOZ_URL: &str = "text/x-moz-url";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AsyncDrop {
    BrowserImage,
    Text,
}

pub(super) fn async_drop(
    formats: &gdk::ContentFormats,
    actions: gdk::DragAction,
) -> Option<AsyncDrop> {
    if !actions.contains(gdk::DragAction::COPY) {
        return None;
    }
    if formats.contain_mime_type(MOZ_URL)
        && formats.mime_types().iter().any(|m| m.starts_with("image/"))
    {
        return Some(AsyncDrop::BrowserImage);
    }
    if !formats.contains_type(gdk::FileList::static_type())
        && !formats.contains_type(gdk::Texture::static_type())
        && !formats.contain_mime_type("text/uri-list")
        && (formats.contain_mime_type(SPACED_UTF8)
            || (formats.contain_mime_type(UTF8) && formats.contain_mime_type(PLAIN)))
    {
        return Some(AsyncDrop::Text);
    }
    None
}

pub(super) async fn read_bytes(stream: gio::InputStream) -> Option<glib::Bytes> {
    let buffer = gio::MemoryOutputStream::new_resizable();
    let flags =
        gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
    buffer
        .splice_future(&stream, flags, glib::Priority::DEFAULT)
        .await
        .ok()?;
    Some(buffer.steal_as_bytes())
}

pub(super) async fn read_drop_text(
    formats: impl IntoIterator<Item = &'static str>,
    mut open: impl AsyncFnMut(&'static str) -> Option<gio::InputStream>,
) -> Option<String> {
    for mime in formats {
        let Some(stream) = open(mime).await else {
            continue;
        };
        if let Some(bytes) = read_bytes(stream).await
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            let text = text.trim_end_matches('\0');
            if !text.trim().is_empty() && !text.contains('\0') {
                return Some(text.to_owned());
            }
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
pub(super) fn formats() -> gdk::ContentFormats {
    gdk::ContentFormats::new(&[UTF8, SPACED_UTF8, PLAIN, MOZ_URL])
}

#[cfg(not(target_os = "windows"))]
impl AsyncDrop {
    pub(super) async fn finish(
        self,
        ui: std::rc::Rc<super::Ui>,
        drop: gdk::Drop,
        monitor: Option<gdk::Monitor>,
    ) {
        use super::{browser, present_result, receive_drop};

        let formats = drop.formats();
        let open = async |mime: &str| {
            drop.read_future(&[mime], glib::Priority::DEFAULT)
                .await
                .ok()
                .map(|(stream, _)| stream)
        };
        let accepted = match self {
            AsyncDrop::Text => {
                let offered = PLAIN_TEXT_FORMATS
                    .into_iter()
                    .filter(|mime| formats.contain_mime_type(mime));
                read_drop_text(offered, open)
                    .await
                    .is_some_and(|text| receive_drop(&ui, &text.to_value(), monitor.as_ref()))
            }
            AsyncDrop::BrowserImage => browser::read(&formats, open).await.is_some_and(|item| {
                let deduplicate = ui.settings.borrow().deduplicate_items;
                let result = item.store(&mut ui.model.borrow_mut(), deduplicate);
                present_result(&ui, result, monitor.as_ref())
            }),
        };
        drop.finish(if accepted {
            gdk::DragAction::COPY
        } else {
            gdk::DragAction::empty()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(bytes: &[u8]) -> gio::InputStream {
        gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes)).upcast()
    }

    #[test]
    fn browser_images_have_one_reader_without_claiming_links_or_file_previews() {
        use gdk::DragAction as Action;
        let uri = "text/uri-list";
        let png = "image/png";
        for types in [
            vec![uri, MOZ_URL, png, PLAIN],
            vec![png, PLAIN, uri, MOZ_URL],
            vec![MOZ_URL, "image/jpeg", UTF8, SPACED_UTF8],
        ] {
            let formats = gdk::ContentFormats::new(&types);
            assert_eq!(
                async_drop(&formats, Action::COPY),
                Some(AsyncDrop::BrowserImage)
            );
            assert_eq!(async_drop(&formats, Action::MOVE), None);
        }
        for types in [
            vec![MOZ_URL, uri, PLAIN],
            vec![png, uri],
            vec![png],
            vec![uri, UTF8, SPACED_UTF8],
            vec![MOZ_URL, "text/html"],
        ] {
            assert_eq!(
                async_drop(&gdk::ContentFormats::new(&types), Action::COPY),
                None
            );
        }
        let text = gdk::ContentFormats::new(&[UTF8, SPACED_UTF8, PLAIN]);
        assert_eq!(async_drop(&text, Action::COPY), Some(AsyncDrop::Text));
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
}
