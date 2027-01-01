//! Rows keep a small copy. Space always loads the original.

use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use gtk::{gdk, prelude::*};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const ICON_SIZE: i32 = 32;
const MAX_EDGE: i32 = 2 * ICON_SIZE;
const CACHE_SIZE: usize = 128;

struct Request {
    path: PathBuf,
    icon: glib::WeakRef<gtk::Image>,
}

thread_local! {
    static CACHE: RefCell<HashMap<PathBuf, gdk::Texture>> = RefCell::new(HashMap::new());
    // Decode one original at a time off the GTK thread. Rows can disappear
    // or be replaced during a bulk drop, an edit, or an Undo.
    static QUEUE: async_channel::Sender<Request> = {
        let (sender, receiver) = async_channel::unbounded::<Request>();
        glib::spawn_future_local(async move {
            while let Ok(request) = receiver.recv().await {
                request.show().await;
            }
        });
        sender
    };
}

pub(super) fn invalidate(path: &Path) {
    CACHE.with_borrow_mut(|cache| cache.remove(path));
}

fn cached(path: &Path) -> Option<gdk::Texture> {
    CACHE.with_borrow(|cache| cache.get(path).cloned())
}

pub(super) fn icon(path: &Path) -> gtk::Image {
    // A fixed slot leaves the filename the same width for every aspect ratio.
    let icon = gtk::Image::from_icon_name("image-x-generic-symbolic");
    icon.set_pixel_size(ICON_SIZE);
    if let Some(texture) = cached(path) {
        icon.set_paintable(Some(&texture));
    } else {
        let request = Request {
            path: path.to_owned(),
            icon: icon.downgrade(),
        };
        QUEUE.with(|queue| {
            let _ = queue.try_send(request);
        });
    }
    icon
}

impl Request {
    async fn show(self) {
        let Some(icon) = self.icon.upgrade().filter(|icon| icon.root().is_some()) else {
            return;
        };
        // A previous request for the same path may have finished while queued.
        if let Some(texture) = cached(&self.path) {
            icon.set_paintable(Some(&texture));
            return;
        }
        let path = self.path.clone();
        let Ok(Some(texture)) = gio::spawn_blocking(move || read(&path)).await else {
            return;
        };
        if icon.root().is_none() {
            return;
        }
        CACHE.with_borrow_mut(|cache| {
            if cache.len() >= CACHE_SIZE {
                cache.clear();
            }
            cache.insert(self.path, texture.clone());
        });
        icon.set_paintable(Some(&texture));
    }
}

fn read(path: &Path) -> Option<gdk::Texture> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 20 * 1024 * 1024 {
        return None;
    }
    shrink(super::image::load(path).ok()?)
}

fn shrink(texture: gdk::Texture) -> Option<gdk::Texture> {
    let (w, h) = (texture.width(), texture.height());
    let edge = w.max(h);
    if edge <= MAX_EDGE {
        return Some(texture);
    }
    let side = |n| ((f64::from(n) * f64::from(MAX_EDGE) / f64::from(edge)).round() as i32).max(1);
    let format = gdk::MemoryFormat::R8g8b8a8;
    let mut download = gdk::TextureDownloader::new(&texture);
    download.set_format(format);
    let (pixels, stride) = download.download_bytes();
    let source = Pixbuf::from_bytes(
        &pixels,
        Colorspace::Rgb,
        true,
        8,
        w,
        h,
        stride.try_into().ok()?,
    );
    let small = source.scale_simple(side(w), side(h), InterpType::Bilinear)?;
    Some(
        gdk::MemoryTexture::new(
            small.width(),
            small.height(),
            format,
            &small.read_pixel_bytes(),
            small.rowstride() as usize,
        )
        .upcast(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run by CI on a private Xvfb display"]
    fn a_replaced_row_gets_the_current_file_even_after_a_failed_read() {
        use std::fs;
        use std::time::{Duration, Instant};

        assert_eq!(std::env::var("YEET_XVFB").as_deref(), Ok("1"));
        gtk::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("図 #1.webp");
        let bad = dir.path().join("unfinished.webp");
        fs::write(&bad, b"RIFF").unwrap();
        let window = gtk::Window::new();
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.set_child(Some(&list));
        let broken = icon(&bad);
        list.append(&broken);
        let detached = icon(&path);
        list.append(&detached);
        list.remove(&detached);
        window.present();

        let show = |data: &[u8], width| {
            fs::write(&path, data).unwrap();
            invalidate(&path);
            let current = icon(&path);
            list.append(&current);
            let deadline = Instant::now() + Duration::from_secs(10);
            while cached(&path).is_none() {
                assert!(Instant::now() < deadline, "thumbnail did not arrive");
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(current.paintable().unwrap().intrinsic_width(), width);
            list.remove(&current);
        };
        show(include_bytes!("../../tests/fixtures/browser-3x2.webp"), 3);
        show(include_bytes!("../../assets/icons/yeet-16.png"), 16);
        assert!(broken.paintable().is_none());
        assert!(detached.paintable().is_none());
        assert!(cached(&bad).is_none());
        window.close();
    }

    #[test]
    fn row_images_fit_twice_the_icon_size_without_upscaling_or_flattening() {
        gdk::Texture::static_type();
        for ((w, h), expected) in [
            ((3, 2), (3, 2)),
            ((64, 64), (64, 64)),
            ((1040, 720), (64, 44)),
            ((720, 1040), (44, 64)),
            ((1, 1024), (1, 64)),
            ((1024, 1), (64, 1)),
        ] {
            let pixels = glib::Bytes::from_owned(vec![128; (w * h * 4) as usize]);
            let original =
                gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &pixels, w as usize * 4);
            let small = shrink(original.clone().upcast()).unwrap();
            assert_eq!((small.width(), small.height()), expected);
            assert_eq!((original.width(), original.height()), (w, h));
            let mut download = gdk::TextureDownloader::new(&small);
            download.set_format(gdk::MemoryFormat::R8g8b8a8);
            let (pixels, _) = download.download_bytes();
            assert_eq!(pixels[3], 128);
        }
    }
}
