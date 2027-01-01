//! A single preview window layout for images, PDFs and text snippets.

use super::{KeyboardAction, Ui, drag_source, keyboard_action, open_path, show_message};
use gtk::prelude::*;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::ShelfItem;

impl Ui {
    pub(super) fn preview_path(self: &Rc<Self>, path: &Path) {
        let model = self.model.borrow();
        let Some(index) = model
            .items()
            .iter()
            .position(|item| item.path == path && item.is_available())
        else {
            self.report_missing(path);
            return;
        };
        let title = super::rows::display_titles(model.items()).swap_remove(index);
        let item = model.items()[index].clone();
        let source_uri = item.source_uri.clone();
        let snippet = item.managed;
        drop(model);
        let window = gtk::Window::builder()
            .title(&title)
            .default_width(720)
            .default_height(520)
            .transient_for(&self.shelf)
            .build();
        if is_image(path) {
            let Ok(texture) = gtk::gdk::Texture::from_file(&gio::File::for_path(path)) else {
                let detail = if File::open(path).is_err() {
                    tr("preview_unreadable")
                } else {
                    tr("preview_image_invalid")
                };
                show_message(
                    &self.shelf,
                    tr("preview_failed"),
                    &format!("{title}\n\n{detail}"),
                );
                return;
            };
            let image = gtk::Picture::for_paintable(&texture);
            image.set_content_fit(gtk::ContentFit::ScaleDown);
            image.set_alternative_text(Some(&title));
            if let Some(source) = source_uri {
                let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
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
                window.set_child(Some(&content));
            } else {
                window.set_child(Some(&image));
            }
        } else if is_pdf(path) {
            match render_pdf_first_page(path) {
                Ok(preview) => {
                    window.set_title(Some(&format!("{} — {title}", tr("pdf_preview"))));
                    window.set_child(Some(&picture(&preview, tr("pdf_preview"))));
                    window.connect_destroy(move |_| cleanup_preview_file(&preview));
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
            if snippet {
                window.set_title(Some(tr(if source_uri.is_some() {
                    "link_preview"
                } else {
                    "text_preview"
                })));
            }
            let text = match source_uri {
                Some(uri) => uri,
                None => match read_preview(path) {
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
            let view = gtk::TextView::new();
            view.set_editable(false);
            view.set_cursor_visible(false);
            view.set_wrap_mode(gtk::WrapMode::WordChar);
            view.set_left_margin(16);
            view.set_right_margin(16);
            view.set_top_margin(12);
            view.set_bottom_margin(12);
            view.buffer().set_text(&text);
            view.update_property(&[
                gtk::accessible::Property::Label(tr("text_preview")),
                gtk::accessible::Property::ReadOnly(true),
                gtk::accessible::Property::MultiLine(true),
            ]);
            let scroll = gtk::ScrolledWindow::builder().child(&view).build();
            window.set_child(Some(&scroll));
        } else if cfg!(target_os = "windows") && is_program(path) {
            // Looking at a file must not run it.
            self.reveal_path(path);
            return;
        } else {
            open_path(path);
            return;
        }
        configure_preview_window(&window, self, item);
        window.present();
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

// Only abbreviate the tooltip. The clipboard and preview need the full URL.
pub(super) fn excerpt_line(line: &str, limit: usize) -> String {
    let mut chars = line.chars();
    let mut part = chars.by_ref().take(limit).collect::<String>();
    if chars.next().is_some() {
        part.push('…');
    }
    part
}

// A captured passage can start with the exact URL of another row. Include
// the next lines on hover without reading a whole document or changing its
// saved contents.
pub(super) fn text_excerpt(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(1024)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = String::from_utf8_lossy(&bytes).replace('\0', "�");
    let lines = text.lines().map(str::trim).filter(|s| !s.is_empty());
    let excerpt = lines
        .take(3)
        .map(|line| excerpt_line(line, 80))
        .collect::<Vec<_>>()
        .join("\n");
    (!excerpt.is_empty()).then_some(excerpt)
}

fn read_preview(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((TEXT_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > TEXT_LIMIT;
    bytes.truncate(TEXT_LIMIT);
    let mut text = decode_text(&bytes).replace('\0', "�");
    if truncated {
        text.push_str("\n\n");
        text.push_str(tr("preview_truncated"));
    }
    Ok(text)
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
            // The preview limit can cut the last character in half.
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

fn has_selected_text(widget: gtk::Widget) -> bool {
    widget
        .downcast_ref::<gtk::TextView>()
        .is_some_and(|view| view.buffer().has_selection())
        || widget
            .downcast_ref::<gtk::Label>()
            .is_some_and(|label| label.selection_bounds().is_some())
}

fn copy_preview_item(window: &gtk::Window, item: &ShelfItem) {
    if !item.is_available() {
        show_message(window, tr("missing_file"), &item.display_name());
    } else if !drag_source::copy_items(&[item], &window.clipboard()) {
        show_message(window, tr("copy_failed"), &item.display_name());
    }
}

fn configure_preview_window(window: &gtk::Window, ui: &Rc<Ui>, opened: ShelfItem) {
    window.set_accessible_role(gtk::AccessibleRole::Dialog);
    window.update_property(&[
        gtk::accessible::Property::Label(tr("preview")),
        gtk::accessible::Property::Description(tr("preview_help")),
        gtk::accessible::Property::KeyShortcuts("Escape Ctrl+C"),
    ]);
    super::close_on_escape(window);

    // The shelf selection may include other revisions, or change while the
    // preview is open. Track the displayed item through a rename by its ID.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let model = Rc::downgrade(&ui.model);
    keys.connect_key_pressed(move |controller, key, _, modifiers| {
        if keyboard_action(key, modifiers) != Some(KeyboardAction::Copy) {
            return glib::Propagation::Proceed;
        }
        let Some(window) = controller.widget().and_downcast::<gtk::Window>() else {
            return glib::Propagation::Proceed;
        };
        if gtk::prelude::GtkWindowExt::focus(&window).is_some_and(has_selected_text) {
            return glib::Propagation::Proceed;
        }
        let current = model.upgrade().and_then(|model| {
            model
                .borrow()
                .items()
                .iter()
                .find(|item| item.id == opened.id)
                .cloned()
        });
        copy_preview_item(&window, current.as_ref().unwrap_or(&opened));
        glib::Propagation::Stop
    });
    window.add_controller(keys);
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
        let preview = read_preview(file.path()).unwrap();
        assert!(preview.starts_with("abc�"));
        assert!(preview.ends_with(tr("preview_truncated")));
        assert!(preview.len() < TEXT_LIMIT + 123);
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
