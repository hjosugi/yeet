//! A single preview window layout for images, PDFs and text snippets.

mod window;

use super::{Ui, open_path, show_message};
use gtk::prelude::*;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::{ShelfItem, excerpt_line};

impl Ui {
    pub(super) fn close_preview(&self) {
        if let Some(window) = self.preview_window.upgrade() {
            window.close();
        }
    }

    pub(super) fn connect_preview_return(self: &Rc<Self>) {
        // The shelf can regain keyboard focus behind a transient window.
        // Never leave one revision on screen while another gets Ctrl+C.
        let weak = Rc::downgrade(self);
        self.shelf.connect_is_active_notify(move |shelf| {
            if shelf.is_active()
                && let Some(ui) = weak.upgrade()
            {
                ui.close_preview();
            }
        });
        // Closing a preview can uncover a row the pointer was resting
        // over. Only show its hint once the user moves the pointer again.
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |controller, _, _| {
            // GTK also synthesises motion with no timestamp on unmap.
            if controller.current_event_time() != gtk::gdk::CURRENT_TIME
                && let Some(ui) = weak.upgrade()
            {
                ui.suppress_row_hints.set(false);
            }
        });
        self.shelf.add_controller(motion);
    }

    pub(super) fn preview_item(self: &Rc<Self>, index: usize) {
        self.close_preview();
        let model = self.model.borrow();
        let Some(item) = model.items().get(index).cloned() else {
            return;
        };
        let path = &item.path;
        if !item.is_available() {
            self.report_missing(path);
            return;
        }
        let title = super::rows::display_titles(model.items()).swap_remove(index);
        drop(model);
        let window = gtk::Window::builder()
            .title(&title)
            .default_width(720)
            .default_height(520)
            .transient_for(&self.shelf)
            .destroy_with_parent(true)
            .build();
        let page = if is_image(path) {
            image_page(&item, &title)
        } else if is_pdf(path) {
            match render_pdf_first_page(path) {
                Ok(preview) => {
                    window.set_title(Some(&format!("{} — {title}", tr("pdf_preview"))));
                    let page = picture(&preview, tr("pdf_preview"));
                    window.connect_destroy(move |_| cleanup_preview_file(&preview));
                    page.upcast()
                }
                Err(error) => {
                    eprintln!(
                        "yeet: PDF preview unavailable for {}: {error}",
                        path.display()
                    );
                    open_path(path);
                    return;
                }
            }
        } else if is_text(path) {
            let source_uri = item.source_uri.clone();
            if item.managed {
                window.set_title(Some(tr(if source_uri.is_some() {
                    "link_preview"
                } else {
                    "text_preview"
                })));
            }
            let (text, truncated) = match source_uri {
                Some(uri) => (uri, false),
                None => match read_preview(path, TEXT_LIMIT) {
                    Ok(text) => text,
                    Err(error) => {
                        eprintln!("yeet: preview unavailable for {}: {error}", path.display());
                        show_message(
                            &self.shelf,
                            tr("preview_failed"),
                            &format!("{title}\n\n{}", tr("preview_unreadable")),
                        );
                        return;
                    }
                },
            };
            if text.is_empty() {
                show_message(&self.shelf, tr("empty_file"), &title);
                return;
            }
            // Keep the truncation notice outside the selectable document.
            if truncated {
                let partial = tr("preview_truncated");
                if item.managed {
                    window.set_title(Some(partial));
                } else {
                    window.set_title(Some(&format!("{partial} — {title}")));
                }
            }
            let view = gtk::TextView::new();
            // A read-only cursor still allows Shift+Arrow to select an excerpt.
            view.set_editable(false);
            view.set_wrap_mode(gtk::WrapMode::WordChar);
            view.set_left_margin(16);
            view.set_right_margin(16);
            view.set_top_margin(12);
            view.set_bottom_margin(12);
            view.buffer().set_text(&text);
            view.buffer().place_cursor(&view.buffer().start_iter());
            view.update_property(&[
                gtk::accessible::Property::Label(tr("text_preview")),
                gtk::accessible::Property::ReadOnly(true),
                gtk::accessible::Property::MultiLine(true),
            ]);
            let scroll = gtk::ScrolledWindow::builder().child(&view).build();
            if item.managed {
                // Keep a short quotation beside the document. Let longer
                // notes grow up to the usual shelf height, then scroll.
                window.set_default_size(super::SHELF_WIDTH, -1);
                scroll.set_min_content_height(super::MIN_LIST_HEIGHT);
                let weak = scroll.downgrade();
                scroll.vadjustment().connect_changed(move |adjustment| {
                    if adjustment.upper() > adjustment.page_size()
                        && let Some(scroll) = weak.upgrade()
                    {
                        let height = adjustment.upper().ceil() as i32;
                        scroll.set_min_content_height(
                            height.clamp(super::MIN_LIST_HEIGHT, super::SHELF_HEIGHT),
                        );
                    }
                });
            }
            scroll.upcast()
        } else if cfg!(target_os = "windows") && is_program(path) {
            // Looking at a file must not run it.
            self.reveal_path(path);
            return;
        } else {
            open_path(path);
            return;
        };
        window::present(&window, self, item, page);
    }
}

fn image_page(item: &ShelfItem, title: &str) -> gtk::Widget {
    let Ok(texture) = super::image::load(&item.path) else {
        // Leave navigation available even when one revision is broken.
        let detail = if File::open(&item.path).is_err() {
            tr("preview_unreadable")
        } else {
            tr("preview_image_invalid")
        };
        let error = gtk::Label::new(Some(&format!(
            "{}\n{title}\n\n{detail}",
            tr("preview_failed")
        )));
        error.set_wrap(true);
        error.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        error.set_justify(gtk::Justification::Center);
        error.set_max_width_chars(44);
        return error.upcast();
    };
    let image = gtk::Picture::for_paintable(&texture);
    image.set_content_fit(gtk::ContentFit::ScaleDown);
    image.set_alternative_text(Some(title));
    if let Some(source) = item.source_uri.clone() {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        // GTK otherwise focuses and selects the address on open. A plain
        // Ctrl+C must copy the picture until the reader selects text.
        image.set_focusable(true);
        image.set_vexpand(true);
        content.append(&image);
        let attribution = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        attribution.set_margin_start(8);
        attribution.set_margin_end(8);
        attribution.set_margin_bottom(8);
        let address = gtk::Label::new(Some(&source));
        address.set_hexpand(true);
        address.set_selectable(true);
        address.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        address.set_tooltip_text(Some(&source));
        attribution.append(&address);
        let copy = gtk::Button::with_label(tr("copy_source"));
        copy.connect_clicked(move |button| {
            button.clipboard().set_text(&source);
            button.set_label(tr("source_copied"));
            let weak = button.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                if let Some(button) = weak.upgrade() {
                    button.set_label(tr("copy_source"));
                }
            });
        });
        attribution.append(&copy);
        content.append(&attribution);
        content.upcast()
    } else {
        image.upcast()
    }
}

fn picture(path: &Path, label: &str) -> gtk::Picture {
    let picture = gtk::Picture::for_filename(path);
    picture.set_can_shrink(true);
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.update_property(&[gtk::accessible::Property::Label(label)]);
    picture
}

const TEXT_LIMIT: usize = 256 * 1024;

// A captured passage can start with the exact URL of another row. Include
// the next lines on hover without reading a whole document or changing its
// saved contents.
pub(super) fn text_excerpt(path: &Path) -> Option<String> {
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
    if truncated {
        bytes.truncate(limit);
        // A valid file need not end on a character boundary at our byte
        // limit. Only drop an unfinished character when we cut the input.
        let last_unit = match &bytes[..] {
            [0xff, 0xfe, .., a, b] => Some(u16::from_le_bytes([*a, *b])),
            [0xfe, 0xff, .., a, b] => Some(u16::from_be_bytes([*a, *b])),
            _ => None,
        };
        if let Some(unit) = last_unit {
            if (0xd800..=0xdbff).contains(&unit) {
                bytes.truncate(limit - 2);
            }
        } else if let Err(error) = std::str::from_utf8(&bytes)
            && error.error_len().is_none()
        {
            bytes.truncate(error.valid_up_to());
        }
    }
    Ok((decode_text(&bytes).replace('\0', "�"), truncated))
}

/// Windows programs still write UTF-16 with a byte order mark and, in many
/// languages, the system code page (Shift-JIS in Japan).
fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|b| unit(*b)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            // A file being written can still have an incomplete last character.
            Err(error) if error.error_len().is_none() => {
                String::from_utf8_lossy(bytes).into_owned()
            }
            Err(_) => decode_code_page(bytes)
                .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned()),
        },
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

/// Files that opening would run.
fn is_program(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "exe"
                    | "com"
                    | "scr"
                    | "msi"
                    | "msp"
                    | "lnk"
                    | "jar"
                    | "vbs"
                    | "vbe"
                    | "jse"
                    | "wsf"
                    | "wsh"
                    | "hta"
                    | "pif"
                    | "cpl"
                    | "reg"
            )
        })
}

pub(super) fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tiff" | "svg"
            )
        })
}

pub(super) fn is_text(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "txt"
                    | "md"
                    | "json"
                    | "toml"
                    | "yaml"
                    | "yml"
                    | "rs"
                    | "py"
                    | "go"
                    | "c"
                    | "h"
                    | "cpp"
                    | "js"
                    | "ts"
                    | "css"
                    | "html"
                    | "log"
                    | "url"
                    | "csv"
                    | "ini"
                    | "xml"
                    | "ps1"
                    | "bat"
                    | "cmd"
            )
        })
}

pub(super) fn is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

fn render_pdf_first_page(path: &Path) -> std::io::Result<PathBuf> {
    render_pdf_first_page_with(path, |path, base| {
        let mut renderer = std::process::Command::new("pdftoppm");
        renderer
            .args([
                "-f",
                "1",
                "-l",
                "1",
                "-singlefile",
                "-scale-to",
                "1400",
                "-png",
            ])
            .arg(path)
            .arg(base);
        hide_console_window(&mut renderer);
        renderer.status().map(|status| status.success())
    })
}

/// Keep a console-subsystem helper from flashing a window over the shelf.
///
/// Release builds of Yeet are GUI-subsystem, so Windows hands any console
/// child it launches a brand new console — a black rectangle that appears and
/// disappears on screen. `CREATE_NO_WINDOW` suppresses it.
#[cfg(target_os = "windows")]
fn hide_console_window(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn hide_console_window(_command: &mut std::process::Command) {}

fn render_pdf_first_page_with(
    path: &Path,
    renderer: impl FnOnce(&Path, &Path) -> std::io::Result<bool>,
) -> std::io::Result<PathBuf> {
    let directory = std::env::temp_dir().join("yeet/previews");
    fs::create_dir_all(&directory)?;
    let base = directory.join(format!("preview-{}", Uuid::new_v4()));
    let preview = base.with_extension("png");
    let rendered = renderer(path, &base);
    match rendered {
        Ok(true) if preview.is_file() => Ok(preview),
        Ok(true) => Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "PDF renderer succeeded without producing a preview image",
        )),
        Ok(false) => {
            cleanup_preview_file(&preview);
            Err(std::io::Error::other("PDF renderer exited unsuccessfully"))
        }
        Err(error) => {
            cleanup_preview_file(&preview);
            Err(error)
        }
    }
}

fn cleanup_preview_file(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!(
            "yeet: could not remove preview file {}: {error}",
            path.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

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
        assert_eq!(decode_text("日本語".as_bytes()), "日本語");
        assert_eq!(decode_text(b"\xEF\xBB\xBFbom"), "bom");
        assert_eq!(decode_text(b"\xFF\xFEa\0\xE5\x65"), "a日");
        assert_eq!(decode_text(b"\xFE\xFF\0a"), "a");
    }

    #[test]
    fn a_preview_never_runs_a_program() {
        assert!(is_program(Path::new("Setup.EXE")));
        assert!(!is_program(Path::new("notes.txt")));
    }

    #[test]
    fn pdf_preview_renderer_returns_and_cleans_a_generated_page() {
        let generated = Rc::new(RefCell::new(None));
        let generated_for_renderer = generated.clone();

        let preview = render_pdf_first_page_with(Path::new("document.pdf"), move |_, base| {
            let output = base.with_extension("png");
            fs::write(&output, b"preview")?;
            *generated_for_renderer.borrow_mut() = Some(output);
            Ok(true)
        })
        .unwrap();

        assert_eq!(generated.borrow().as_ref(), Some(&preview));
        assert!(preview.is_file());
        cleanup_preview_file(&preview);
        assert!(!preview.exists());
    }

    #[test]
    fn failed_pdf_preview_removes_partial_output() {
        let generated = Rc::new(RefCell::new(None));
        let generated_for_renderer = generated.clone();

        let result = render_pdf_first_page_with(Path::new("document.pdf"), move |_, base| {
            let output = base.with_extension("png");
            fs::write(&output, b"partial preview")?;
            *generated_for_renderer.borrow_mut() = Some(output);
            Ok(false)
        });

        assert!(result.is_err());
        assert!(!generated.borrow().as_ref().unwrap().exists());
    }

    #[test]
    fn unavailable_pdf_renderer_is_reported_for_default_app_fallback() {
        let result = render_pdf_first_page_with(Path::new("DOCUMENT.PDF"), |_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "pdftoppm missing",
            ))
        });

        assert!(is_pdf(Path::new("DOCUMENT.PDF")));
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::NotFound);
    }
}
