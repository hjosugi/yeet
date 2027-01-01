//! Firefox advertises a page URL as well as the pixels of a dragged image.
//! Only use bytes offered by the source. Never download the advertised URL.

use super::transfer::{MOZ_URL, read_bytes, read_drop_text};
use super::{DropPayload, add_drop_payload};
use gtk::{gdk, prelude::*};
use yeet::model::{AddReport, ShelfModel};
use yeet::uri::is_web_uri;

pub(super) enum BrowserItem {
    Picture {
        png: glib::Bytes,
        size: (i32, i32),
        source: Option<String>,
    },
    Uris(DropPayload),
}

impl BrowserItem {
    pub(super) fn store(
        self,
        model: &mut ShelfModel,
        deduplicate: bool,
    ) -> std::io::Result<AddReport> {
        match self {
            Self::Picture { png, size, source } => model.add_png(&png, size, source, deduplicate),
            Self::Uris(uris) => add_drop_payload(model, uris, deduplicate),
        }
    }
}

pub(super) async fn read(
    formats: &gdk::ContentFormats,
    mut open: impl AsyncFnMut(&str) -> Option<gio::InputStream>,
) -> Option<BrowserItem> {
    let mut uris = DropPayload::default();
    if formats.contain_mime_type("text/uri-list")
        && let Some(text) = read_drop_text(["text/uri-list"], &mut open).await
        && let Some(list) = DropPayload::from_uri_list(&text)
    {
        // A thumbnail must never displace real files or a multi-URL drop.
        if !list.paths.is_empty() || list.remote_uris.len() > 1 {
            return Some(BrowserItem::Uris(list));
        }
        uris = list;
    }
    if uris.remote_uris.is_empty()
        && let Some(stream) = open(MOZ_URL).await
        && let Some(bytes) = read_bytes(stream).await
        && let Some(url) = mozilla_url(&bytes)
    {
        uris.remote_uris.push(url);
    }

    // Prefer lossless pixels even when a lossy representation was offered
    // first. Some Firefox formats are advertised but carry no data.
    let mut types = formats.mime_types();
    types.retain(|mime| mime.starts_with("image/"));
    types.sort_by_key(|mime| mime.as_str() != "image/png");
    for mime in types {
        let Some(stream) = open(&mime).await else {
            continue;
        };
        let Some(bytes) = read_bytes(stream).await.filter(|b| !b.is_empty()) else {
            continue;
        };
        let decoded = gio::spawn_blocking(move || {
            crate::ui::image::decode(&bytes).map(|texture| {
                (
                    texture.save_to_png_bytes(),
                    (texture.width(), texture.height()),
                )
            })
        })
        .await;
        if let Ok(Ok((png, size))) = decoded {
            return Some(BrowserItem::Picture {
                png,
                size,
                source: uris.remote_uris.pop(),
            });
        }
    }
    (!uris.remote_uris.is_empty()).then_some(BrowserItem::Uris(uris))
}

// text/x-moz-url has the address on the first line and a title on the
// second. Mozilla uses UTF-16, while some sources supply UTF-8.
fn mozilla_url(bytes: &[u8]) -> Option<String> {
    let decode = match bytes {
        [0xff, 0xfe, ..] | [b'h' | b'H', 0, ..] => Some(u16::from_le_bytes as fn([u8; 2]) -> u16),
        [0xfe, 0xff, ..] | [0, b'h' | b'H', ..] => Some(u16::from_be_bytes as fn([u8; 2]) -> u16),
        _ => None,
    };
    let text = if let Some(decode) = decode {
        let (pairs, tail) = bytes.as_chunks::<2>();
        if !tail.is_empty() {
            return None;
        }
        let words = pairs.iter().copied().map(decode).collect::<Vec<_>>();
        String::from_utf16(&words).ok()?
    } else {
        std::str::from_utf8(bytes).ok()?.to_owned()
    };
    let address = text
        .trim_start_matches('\u{feff}')
        .lines()
        .next()?
        .trim_end_matches('\0')
        .trim();
    (is_web_uri(address) && !address.contains(char::is_control)).then(|| address.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PAGE: &str = "https://example.org/search?result=1";
    const PNG: &[u8] = include_bytes!("../../../assets/icons/yeet-16.png");

    fn receive(offers: &[(&str, &[u8])]) -> (Option<BrowserItem>, Vec<String>) {
        // Match attach_drop_target: register the texture type before any worker
        // decodes pixels. First-use PNG and JPEG initialization can deadlock
        // when these headless tests run in parallel without a GTK window.
        gdk::Texture::static_type();
        let types: Vec<_> = offers.iter().map(|&(mime, _)| mime).collect();
        let formats = gdk::ContentFormats::new(&types);
        let mut reads = Vec::new();
        let item = glib::MainContext::new().block_on(read(&formats, async |mime: &str| {
            reads.push(mime.to_owned());
            let bytes = offers.iter().find(|(name, _)| *name == mime)?.1;
            Some(gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes)).upcast())
        }));
        (item, reads)
    }

    #[test]
    fn firefox_page_and_pixels_make_one_picture_in_every_offer_order() {
        let page = format!("# link target\r\n{PAGE}\r\n");
        let mut offers: [(&str, &[u8]); 4] = [
            ("text/uri-list", page.as_bytes()),
            (MOZ_URL, b""),
            ("image/jpeg", b"unused"),
            ("image/png", PNG),
        ];
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let mut model = ShelfModel::empty(state.clone());
        // Exercise all 4! permutations, including URI-first and PNG-last.
        // Repeat on the same shelf, as when collecting from search results.
        let mut first = None;
        for i in 0..4 {
            offers.swap(0, i);
            for j in 1..4 {
                offers.swap(1, j);
                for k in 2..4 {
                    offers.swap(2, k);
                    let (item, reads) = receive(&offers);
                    assert_eq!(reads, ["text/uri-list", "image/png"]);
                    let report = item.unwrap().store(&mut model, true).unwrap();
                    let stored = &model.items()[0];
                    if let Some(id) = first {
                        assert_eq!(report.duplicate_ids, [id]);
                        assert_eq!(report.added, 0);
                    } else {
                        assert_eq!(report.added_ids, [stored.id]);
                        first = Some(stored.id);
                    }
                    assert_eq!(stored.source_uri.as_deref(), Some(PAGE));
                    assert_eq!(stored.mime_type.as_deref(), Some("image/png"));
                    assert_eq!(stored.shortcut_uri(), None);
                    let bytes = glib::Bytes::from_owned(fs::read(&stored.path).unwrap());
                    let texture = gdk::Texture::from_bytes(&bytes).unwrap();
                    assert_eq!((texture.width(), texture.height()), (16, 16));
                    offers.swap(2, k);
                }
                offers.swap(1, j);
            }
            offers.swap(0, i);
        }
        assert_eq!(ShelfModel::load(state).unwrap().items().len(), 1);
        let (item, _) = receive(&offers);
        assert_eq!(item.unwrap().store(&mut model, false).unwrap().added, 1);
        let pictures = model.items();
        assert_eq!(pictures.len(), 2);
        for item in pictures {
            assert_eq!(
                item.path.file_name().unwrap().to_str().unwrap(),
                item.display_name()
            );
            assert!(item.display_name().ends_with(".png"));
        }
        assert_ne!(pictures[0].display_name(), pictures[1].display_name());
    }

    #[test]
    fn empty_or_invalid_first_image_tries_the_next_before_using_the_link() {
        let jpeg = include_bytes!("../../../tests/fixtures/browser-3x2.jpg");
        let moz: Vec<u8> = format!("{PAGE}\n写真 🍵")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        for broken in [b"".as_slice(), b"not a PNG"] {
            let (item, reads) =
                receive(&[("image/png", broken), ("image/jpeg", jpeg), (MOZ_URL, &moz)]);
            let Some(BrowserItem::Picture {
                png: bytes,
                size,
                source,
            }) = item
            else {
                panic!("expected JPEG pixels");
            };
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            let texture = gdk::Texture::from_bytes(&bytes).unwrap();
            assert_eq!((texture.width(), texture.height()), (3, 2));
            assert_eq!(size, (3, 2));
            assert_eq!(source.as_deref(), Some(PAGE));
            assert_eq!(reads, [MOZ_URL, "image/png", "image/jpeg"]);
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn webp_only_offer_keeps_both_the_image_and_source() {
        let image = include_bytes!("../../../tests/fixtures/browser-3x2.webp");
        let (item, reads) = receive(&[("image/webp", image), ("text/uri-list", PAGE.as_bytes())]);
        let Some(BrowserItem::Picture { png, size, source }) = item else {
            panic!("a WebP drop must not turn into a shortcut");
        };
        assert_eq!(reads, ["text/uri-list", "image/webp"]);
        assert_eq!(source.as_deref(), Some(PAGE));
        assert_eq!(size, (3, 2));
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let (item, _) = receive(&[
            ("image/webp", &image[..20]),
            ("text/uri-list", PAGE.as_bytes()),
        ]);
        let Some(BrowserItem::Uris(uris)) = item else {
            panic!("a broken image should still leave the source link");
        };
        assert_eq!(uris.remote_uris, [PAGE]);
    }

    #[test]
    fn mozilla_url_takes_only_the_address_and_rejects_truncated_data() {
        let text = format!("\u{feff}{PAGE}\r\n写真 🍵");
        assert_eq!(mozilla_url(text.as_bytes()).as_deref(), Some(PAGE));
        for encode in [u16::to_le_bytes, u16::to_be_bytes] {
            let mut bytes: Vec<_> = text.encode_utf16().flat_map(encode).collect();
            assert_eq!(mozilla_url(&bytes).as_deref(), Some(PAGE));
            bytes.pop();
            assert_eq!(mozilla_url(&bytes), None);
        }
        assert_eq!(mozilla_url(b"file:///tmp/photo\nfile"), None);
        assert_eq!(mozilla_url(b"https://example.org/a\0b"), None);
    }

    #[test]
    fn failed_images_fall_back_to_the_link_only_when_there_is_one() {
        let (item, _) = receive(&[(MOZ_URL, PAGE.as_bytes()), ("image/png", b"broken")]);
        let Some(BrowserItem::Uris(list)) = item else {
            panic!("missing fallback link");
        };
        assert_eq!(list.remote_uris, [PAGE]);
        let (empty, _) = receive(&[(MOZ_URL, b""), ("image/png", b"")]);
        assert!(empty.is_none());
        let (picture, _) = receive(&[(MOZ_URL, b"javascript:void(0)"), ("image/png", PNG)]);
        assert!(matches!(
            picture,
            Some(BrowserItem::Picture { source: None, .. })
        ));
    }

    #[test]
    fn a_preview_does_not_replace_a_file_list_or_multiple_links() {
        for list in [
            "file:///tmp/example.png",
            "https://example.org/one\nhttps://example.org/two",
        ] {
            let (item, reads) = receive(&[
                (MOZ_URL, PAGE.as_bytes()),
                ("image/png", PNG),
                ("text/uri-list", list.as_bytes()),
            ]);
            assert!(matches!(item, Some(BrowserItem::Uris(_))));
            assert_eq!(reads, ["text/uri-list"]);
        }
    }
}
