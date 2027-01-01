//! A single preview window layout for images, PDFs and text snippets.

mod text;
mod window;

pub(super) use text::text_excerpt;

use super::{Ui, open_path, show_message};
use gtk::prelude::*;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use uuid::Uuid;
use yeet::i18n::tr;
use yeet::model::ShelfItem;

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
            match text::page(&window, &item, &title) {
                Ok(Some(page)) => page.upcast(),
                Ok(None) => {
                    show_message(&self.shelf, tr("empty_file"), &title);
                    return;
                }
                Err(error) => {
                    eprintln!("yeet: preview unavailable for {}: {error}", path.display());
                    show_message(
                        &self.shelf,
                        tr("preview_failed"),
                        &format!("{title}\n\n{}", tr("preview_unreadable")),
                    );
                    return;
                }
            }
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

// A stationary pointer can end up over the title when the preview opens.
// Only cover the content with a tooltip if it adds missing information.
fn elide_with_tooltip(label: &gtk::Label) {
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    label.set_has_tooltip(true);
    label.connect_query_tooltip(|label, _, _, _, tooltip| {
        if !label.layout().is_ellipsized() {
            return false;
        }
        tooltip.set_text(Some(&label.text()));
        true
    });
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
        error.set_focusable(true);
        error.add_css_class("preview-page");
        return error.upcast();
    };
    let image = gtk::Picture::for_paintable(&texture);
    image.set_content_fit(gtk::ContentFit::ScaleDown);
    image.set_alternative_text(Some(title));
    // Keep a focus target when an arrow becomes unavailable. On web
    // images this also prevents GTK selecting the address on open.
    image.set_focusable(true);
    image.add_css_class("preview-page");
    if let Some(source) = item.source_uri.clone() {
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
        elide_with_tooltip(&address);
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
