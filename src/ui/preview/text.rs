//! Bounded text previews and shelf excerpts share the same decoder.

#[cfg(target_os = "linux")]
mod drag;

use crate::ui::{MIN_LIST_HEIGHT, SHELF_HEIGHT, SHELF_WIDTH};
use gtk::prelude::*;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use yeet::i18n::tr;
use yeet::model::{ShelfItem, excerpt_line};

pub(super) fn page(
    window: &gtk::Window,
    item: &ShelfItem,
    title: &str,
) -> io::Result<Option<(gtk::ScrolledWindow, bool)>> {
    let (text, truncated) = match &item.source_uri {
        Some(uri) => (uri.clone(), false),
        None => read_preview(&item.path, TEXT_LIMIT)?,
    };
    if text.is_empty() {
        return Ok(None);
    }
    // The truncation notice must never become part of the clipboard text.
    if let Some(name) = item.link_title() {
        window.set_title(Some(name));
    } else if item.managed {
        let key = if truncated {
            "preview_truncated"
        } else if item.source_uri.is_some() {
            "link_preview"
        } else {
            "text_preview"
        };
        window.set_title(Some(tr(key)));
    } else if truncated {
        window.set_title(Some(&format!("{} — {title}", tr("preview_truncated"))));
    }

    let view = gtk::TextView::new();
    // A read-only cursor still allows Shift+Arrow to select an excerpt.
    view.set_editable(false);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_left_margin(16);
    view.set_right_margin(16);
    view.set_top_margin(12);
    view.set_bottom_margin(12);
    let buffer = view.buffer();
    buffer.set_text(&text);
    buffer.place_cursor(&buffer.start_iter());
    #[cfg(target_os = "linux")]
    drag::attach(window, &view);
    view.update_property(&[
        gtk::accessible::Property::Label(tr(if item.shortcut_uri().is_some() {
            "link_preview"
        } else {
            "text_preview"
        })),
        gtk::accessible::Property::ReadOnly(true),
        gtk::accessible::Property::MultiLine(true),
    ]);
    let scroll = gtk::ScrolledWindow::builder().child(&view).build();
    if item.managed {
        // Keep a short quotation beside the document. Let longer
        // notes grow up to the usual shelf height, then scroll.
        window.set_default_size(SHELF_WIDTH, -1);
        scroll.set_min_content_height(MIN_LIST_HEIGHT);
        let weak = scroll.downgrade();
        scroll.vadjustment().connect_changed(move |adjustment| {
            if adjustment.upper() > adjustment.page_size()
                && let Some(scroll) = weak.upgrade()
            {
                let height = adjustment.upper().ceil() as i32;
                scroll.set_min_content_height(height.clamp(MIN_LIST_HEIGHT, SHELF_HEIGHT));
            }
        });
    }
    Ok(Some((scroll, truncated)))
}

const TEXT_LIMIT: usize = 256 * 1024;

// A captured passage can start with the exact URL of another row. Include
// the next lines on hover without reading a whole document or changing its
// saved contents.
pub(in crate::ui) fn text_excerpt(path: &Path) -> Option<String> {
    let (text, truncated) = read_preview(path, 1024).ok()?;
    let mut lines = text.lines().map(str::trim).filter(|s| !s.is_empty());
    let mut excerpt = lines
        .by_ref()
        .take(3)
        .map(|line| excerpt_line(line, 80))
        .collect::<Vec<_>>()
        .join("\n");
    if (truncated || lines.next().is_some()) && !excerpt.is_empty() && !excerpt.ends_with('…') {
        excerpt.push('…');
    }
    (!excerpt.is_empty()).then_some(excerpt)
}

fn read_preview(path: &Path, limit: usize) -> io::Result<(String, bool)> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > limit;
    bytes.truncate(limit);
    Ok((decode_text(&bytes, truncated).replace('\0', "�"), truncated))
}

/// A byte limit can split a UTF-8 character or a UTF-16 surrogate pair.
/// Only discard that suffix when this preview actually cut the file.
fn decode_text(bytes: &[u8], truncated: bool) -> String {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let mut units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|b| unit(*b)).collect();
        if truncated && matches!(units.last(), Some(0xd800..=0xdbff)) {
            units.pop();
        }
        String::from_utf16_lossy(&units)
    };
    let (bytes, bom) = match bytes {
        [0xff, 0xfe, rest @ ..] => return utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => return utf16(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => (rest, true),
        _ => (bytes, false),
    };
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(error) if truncated && error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(error) if bom || error.error_len().is_none() => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        // Some Windows applications still use the system code page.
        Err(_) => {
            decode_code_page(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
        }
    }
}

#[cfg(target_os = "windows")]
fn decode_code_page(bytes: &[u8]) -> Option<String> {
    use windows::Win32::Globalization::{CP_ACP, MB_ERR_INVALID_CHARS, MultiByteToWideChar};

    let length = unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes, None) };
    let mut units = vec![0; usize::try_from(length).ok().filter(|length| *length > 0)?];
    let written =
        unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes, Some(&mut units)) };
    (written == length).then(|| String::from_utf16_lossy(&units))
}

#[cfg(not(target_os = "windows"))]
fn decode_code_page(_bytes: &[u8]) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn tooltips_mark_only_truncated_links_and_keep_whole_characters() {
        let mut link = String::from("https://example.org/");
        link.extend(std::iter::repeat_n('文', 95 - link.len()));
        link.push('🍵');
        assert_eq!(excerpt_line(&link, 96), link);
        assert_eq!(excerpt_line(&format!("{link}?v=3"), 96), format!("{link}…"));
    }

    #[test]
    fn an_excerpt_distinguishes_a_quote_starting_with_a_link_from_the_link_alone() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert_eq!(text_excerpt(file.path()), None);
        fs::write(file.path(), "one\ntwo\nthree\nfour").unwrap();
        assert_eq!(text_excerpt(file.path()).unwrap(), "one\ntwo\nthree…");
        let url = "https://example.org/notes";
        let contents = format!("{url}\r\n\n明日の相談会\0 🍵\n{}\nmore", "a".repeat(4096));
        fs::write(file.path(), &contents).unwrap();
        let expected = format!("{url}\n明日の相談会� 🍵\n{}…", "a".repeat(80));
        assert_eq!(text_excerpt(file.path()), Some(expected));
        assert_eq!(fs::read_to_string(file.path()).unwrap(), contents);
    }

    #[test]
    fn text_preview_bounds_reads_and_replaces_embedded_nuls() {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(
            file.path(),
            format!("abc\0{}", "x".repeat(TEXT_LIMIT + 123)),
        )
        .unwrap();
        let (preview, truncated) = read_preview(file.path(), TEXT_LIMIT).unwrap();
        assert!(truncated);
        assert!(preview.starts_with("abc�"));
        assert!(preview.ends_with("xxx"));
        assert_eq!(preview.chars().count(), TEXT_LIMIT);
    }

    #[test]
    fn a_limited_preview_only_selects_complete_characters_from_the_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        for bom in ["", "\u{feff}"] {
            let sample = format!("{bom}会🍵");
            fs::write(file.path(), &sample).unwrap();
            for limit in sample.len() - 3..sample.len() {
                let (text, truncated) = read_preview(file.path(), limit).unwrap();
                assert_eq!((text.as_str(), truncated), ("会", true));
            }
            let (text, truncated) = read_preview(file.path(), sample.len()).unwrap();
            assert_eq!((text.as_str(), truncated), ("会🍵", false));
        }
        for convert in [u16::to_le_bytes, u16::to_be_bytes] {
            let bytes = "\u{feff}会🍵"
                .encode_utf16()
                .flat_map(convert)
                .collect::<Vec<_>>();
            fs::write(file.path(), bytes).unwrap();
            let (text, truncated) = read_preview(file.path(), 6).unwrap();
            assert_eq!((text.as_str(), truncated), ("会", true));
        }
        fs::write(file.path(), format!("{}会🍵", " ".repeat(1020))).unwrap();
        assert_eq!(text_excerpt(file.path()).as_deref(), Some("会…"));
    }

    #[test]
    fn text_in_the_encodings_windows_writes_is_readable() {
        assert_eq!(decode_text("日本語".as_bytes(), false), "日本語");
        assert_eq!(decode_text(b"\xEF\xBB\xBFbom", false), "bom");
        assert_eq!(decode_text(b"\xFF\xFEa\0\xE5\x65", false), "a日");
        assert_eq!(decode_text(b"\xFE\xFF\0a", false), "a");
    }
}
