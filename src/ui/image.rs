//! Decode the same pixels for a thumbnail, a preview and a browser drop.

use gtk::{gdk, prelude::*};
use std::path::Path;

pub(super) fn load(path: &Path) -> Result<gdk::Texture, glib::Error> {
    let file = gio::File::for_path(path);
    let (bytes, _) = file.load_bytes(gio::Cancellable::NONE)?;
    decode(&bytes)
}

pub(super) fn decode(bytes: &glib::Bytes) -> Result<gdk::Texture, glib::Error> {
    let result = gdk::Texture::from_bytes(bytes);
    // Nix can lack the pixbuf loader. A bundled GTK with Glycin may also
    // expect a separate decoder installed on the host.
    #[cfg(target_os = "linux")]
    if result.is_err()
        && let Some(texture) = webp(bytes)
    {
        return Ok(texture);
    }
    result
}

#[cfg(target_os = "linux")]
fn webp(bytes: &[u8]) -> Option<gdk::Texture> {
    use gdk::MemoryFormat::{R8g8b8, R8g8b8a8};
    use image_webp::WebPDecoder;
    use std::io::Cursor;

    // Cap the decoded frame before allocating it, even for tiny inputs.
    const MAX_FRAME_BYTES: usize = 128 * 1024 * 1024;
    let mut decoder = WebPDecoder::new(Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    let size = decoder.output_buffer_size()?;
    if size == 0 || size > MAX_FRAME_BYTES {
        return None;
    }
    let (format, channels) = if decoder.has_alpha() {
        (R8g8b8a8, 4)
    } else {
        (R8g8b8, 3)
    };
    let mut pixels = vec![0; size];
    decoder.read_image(&mut pixels).ok()?;
    let texture = gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        format,
        &glib::Bytes::from_owned(pixels),
        width as usize * channels,
    );
    Some(texture.upcast())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use image_webp::{ColorType, WebPEncoder};

    #[test]
    fn webp_keeps_both_rows_and_straight_alpha() {
        gdk::Texture::static_type();
        for (color, format, stride) in [
            (ColorType::Rgb8, gdk::MemoryFormat::R8g8b8, 9),
            (ColorType::Rgba8, gdk::MemoryFormat::R8g8b8a8, 12),
        ] {
            let pixels: Vec<_> = (0..stride * 2).map(|i| 10 * i as u8 + 5).collect();
            let mut data = Vec::new();
            WebPEncoder::new(&mut data)
                .encode(&pixels, 3, 2, color)
                .unwrap();
            let texture = webp(&data).unwrap();
            assert_eq!((texture.width(), texture.height()), (3, 2));
            let mut download = gdk::TextureDownloader::new(&texture);
            download.set_format(format);
            let (bytes, pitch) = download.download_bytes();
            assert_eq!(&bytes[..stride], &pixels[..stride]);
            assert_eq!(&bytes[pitch..pitch + stride], &pixels[stride..]);
        }
    }

    #[test]
    fn broken_or_oversized_webp_has_no_fallback() {
        let data = include_bytes!("../../tests/fixtures/browser-3x2.webp");
        for end in 0..data.len() - 1 {
            assert!(webp(&data[..end]).is_none(), "prefix length {end}");
        }
        assert!(webp(include_bytes!("../../tests/fixtures/browser-3x2.jpg")).is_none());
        // A lossless header with both 14-bit dimensions set to their maximum.
        let mut large = *data;
        large[21..25].copy_from_slice(&0x0fff_ffff_u32.to_le_bytes());
        assert!(webp(&large).is_none());
    }
}
