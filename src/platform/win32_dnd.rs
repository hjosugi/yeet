//! Native OLE drag-and-drop and clipboard for Windows.
//!
//! GTK 4's Win32 backend reads shell ID lists but not `CF_HDROP`, so a drag from
//! an application that offers only file paths or text is refused. In the other
//! direction, a drag out of a GTK application carries no format that Explorer,
//! a browser or an editor understands. Yeet therefore talks to OLE itself.

use gdk_win32::Win32Surface;
use gtk::prelude::*;
use std::cell::Cell;
use std::io::Write;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::Foundation::{COLORREF, HGLOBAL, HWND, LPARAM, POINT, POINTL, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IDataObject,
    STGMEDIUM, STGMEDIUM_0, TYMED_GDI, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::{GetClipboardFormatNameW, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY,
    DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropSource, IDropTarget, IDropTarget_Impl,
    OleFlushClipboard, OleGetClipboard, OleSetClipboard, RegisterDragDrop, ReleaseStgMedium,
    RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::Shell::{
    CLSID_DragDropHelper, DROPFILES, DragQueryFileW, FD_ATTRIBUTES, FD_FILESIZE, FILEDESCRIPTORW,
    HDROP, IDragSourceHelper, IDropTargetHelper, IShellItemImageFactory, SHCreateDataObject,
    SHCreateItemFromParsingName, SHDRAGIMAGE, SHDoDragDrop, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_LBUTTONUP};
use windows::core::{HSTRING, PCWSTR, Ref, implement};

/// What another application handed over, in the order Yeet prefers it.
#[derive(Debug, Eq, PartialEq)]
pub enum Incoming {
    Files(Vec<PathBuf>),
    /// Files that exist only inside the source, such as mail attachments and
    /// the contents of a ZIP folder. These are Yeet's own temporary copies.
    Copies(Vec<PathBuf>),
    Link(String),
    Text(String),
    /// An encoded image file: PNG, or a BMP rebuilt from a device bitmap.
    Image(Vec<u8>),
}

/// How a shelf window answers a drag from another application.
pub struct DropHandler {
    /// False while Yeet's own drag is running.
    pub accepts: Box<dyn Fn() -> bool>,
    pub enter: Box<dyn Fn()>,
    pub leave: Box<dyn Fn()>,
    pub drop: Box<dyn Fn(Incoming)>,
}

fn hwnd_of(window: &gtk::Window) -> Option<HWND> {
    let surface = window.surface()?.downcast::<Win32Surface>().ok()?;
    Some(HWND(surface.handle().0))
}

/// Replace GTK's drop target on this window with Yeet's, now and after every
/// later realize.
pub fn register_drop_target(window: &gtk::Window, handler: DropHandler) {
    let handler = Rc::new(handler);
    let attach = move |window: &gtk::Window| {
        let Some(hwnd) = hwnd_of(window) else {
            return;
        };
        let target: IDropTarget = DropTarget {
            hwnd,
            handler: handler.clone(),
            effect: Cell::new(DROPEFFECT_NONE),
            // Without the helper the drag still works; only its image is not
            // drawn while the pointer is over Yeet.
            image: unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }
                .ok(),
        }
        .into();
        // GDK registered its own target when it created the surface.
        unsafe {
            let _ = RevokeDragDrop(hwnd);
            if let Err(error) = RegisterDragDrop(hwnd, &target) {
                eprintln!("yeet: could not accept drops: {error}");
            }
        }
    };
    if window.is_realized() {
        attach(window);
    }
    window.connect_realize(attach);
}

#[implement(IDropTarget)]
struct DropTarget {
    hwnd: HWND,
    handler: Rc<DropHandler>,
    effect: Cell<DROPEFFECT>,
    image: Option<IDropTargetHelper>,
}

/// Yeet only refers to files, so it answers "copy" and never "move": a move
/// tells the source to delete its original.
fn choose_effect(allowed: DROPEFFECT) -> DROPEFFECT {
    if allowed.0 & DROPEFFECT_COPY.0 != 0 {
        DROPEFFECT_COPY
    } else if allowed.0 & DROPEFFECT_LINK.0 != 0 {
        DROPEFFECT_LINK
    } else {
        DROPEFFECT_NONE
    }
}

fn to_point(point: &POINTL) -> POINT {
    POINT {
        x: point.x,
        y: point.y,
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: OLE passes a valid in/out effect for the length of the call.
        let effect = unsafe { &mut *effect };
        let chosen = match data.as_ref() {
            Some(data) if (self.handler.accepts)() && has_content(data) => choose_effect(*effect),
            _ => DROPEFFECT_NONE,
        };
        self.effect.set(chosen);
        *effect = chosen;
        if let (Some(helper), Some(data)) = (self.image.as_ref(), data.as_ref()) {
            let _ = unsafe { helper.DragEnter(self.hwnd, data, &to_point(point), chosen) };
        }
        if chosen != DROPEFFECT_NONE {
            (self.handler.enter)();
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: as above.
        unsafe { *effect = self.effect.get() };
        if let Some(helper) = self.image.as_ref() {
            let _ = unsafe { helper.DragOver(&to_point(point), self.effect.get()) };
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if let Some(helper) = self.image.as_ref() {
            let _ = unsafe { helper.DragLeave() };
        }
        (self.handler.leave)();
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: as above.
        let effect = unsafe { &mut *effect };
        let chosen = self.effect.get();
        if let (Some(helper), Some(data)) = (self.image.as_ref(), data.as_ref()) {
            let _ = unsafe { helper.Drop(data, &to_point(point), chosen) };
        }
        (self.handler.leave)();
        if std::env::var_os("YEET_DEBUG").is_some()
            && let Some(data) = data.as_ref()
        {
            trace_formats(data);
        }
        // The data object is only usable during this call, so read it now.
        let incoming = data.as_ref().and_then(read);
        match incoming {
            Some(incoming) if chosen != DROPEFFECT_NONE => {
                *effect = chosen;
                (self.handler.drop)(incoming);
            }
            _ => *effect = DROPEFFECT_NONE,
        }
        Ok(())
    }
}

fn registered(name: &str) -> u16 {
    let name = HSTRING::from(name);
    // Registered formats are 0xC000..0xFFFF, so the value fits.
    unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) as u16 }
}

/// `YEET_DEBUG` output: what a source offered, for when a drop is not taken.
fn trace_formats(data: &IDataObject) {
    let Ok(formats) = (unsafe { data.EnumFormatEtc(DATADIR_GET.0 as u32) }) else {
        return;
    };
    let mut one = [FORMATETC::default()];
    while unsafe { formats.Next(&mut one, None) }.0 == 0 {
        let format = one[0].cfFormat;
        let mut name = [0u16; 128];
        let length = unsafe { GetClipboardFormatNameW(u32::from(format), &mut name) };
        let name = match usize::try_from(length) {
            Ok(length) if length > 0 => String::from_utf16_lossy(&name[..length]),
            _ => format!("format {format}"),
        };
        eprintln!(
            "yeet: drop offers {name} (tymed {}, index {})",
            one[0].tymed, one[0].lindex
        );
    }
}

fn request(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn offers(data: &IDataObject, format: u16) -> bool {
    unsafe { data.QueryGetData(&request(format)) }.0 == 0
}

fn has_content(data: &IDataObject) -> bool {
    [
        CF_HDROP.0,
        registered("FileGroupDescriptorW"),
        registered("UniformResourceLocatorW"),
        CF_UNICODETEXT.0,
        registered("PNG"),
        CF_DIBV5.0,
        CF_DIB.0,
    ]
    .into_iter()
    .any(|format| offers(data, format))
        || unsafe { data.QueryGetData(&gdi_request()) }.0 == 0
}

fn gdi_request() -> FORMATETC {
    FORMATETC {
        tymed: TYMED_GDI.0 as u32,
        ..request(CF_BITMAP.0)
    }
}

/// Some programs drag only a GDI bitmap. Turn it into a BMP file.
fn gdi_bitmap(data: &IDataObject) -> Option<Vec<u8>> {
    let mut medium = unsafe { data.GetData(&gdi_request()) }.ok()?;
    let result = if medium.tymed == TYMED_GDI.0 as u32 {
        // SAFETY: the medium says which union member is set.
        device_independent(unsafe { medium.u.hBitmap }).and_then(|dib| bitmap_file(&dib))
    } else {
        None
    };
    unsafe { ReleaseStgMedium(&mut medium) };
    result
}

/// The 32-bit device-independent form of a GDI bitmap.
fn device_independent(bitmap: HBITMAP) -> Option<Vec<u8>> {
    let mut measured = BITMAP::default();
    let read = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&raw mut measured).cast()),
        )
    };
    let width = usize::try_from(measured.bmWidth).ok()?;
    let height = measured.bmHeight.unsigned_abs() as usize;
    let length = width.checked_mul(height)?.checked_mul(4)?;
    if read == 0 || length == 0 || length > 256 * 1024 * 1024 {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: measured.bmWidth,
            biHeight: i32::try_from(height).ok()?,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; length];
    let lines = unsafe {
        let context = CreateCompatibleDC(None);
        let lines = GetDIBits(
            context,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(context);
        lines
    };
    if lines == 0 {
        return None;
    }
    let header = info.bmiHeader;
    let mut dib = Vec::with_capacity(40 + length);
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&header.biWidth.to_le_bytes());
    dib.extend_from_slice(&header.biHeight.to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.resize(40, 0); // uncompressed, no palette
    dib.extend_from_slice(&pixels);
    Some(dib)
}

/// Run `use_memory` on the global memory the data object returns for `format`.
fn with_global<T>(
    data: &IDataObject,
    format: u16,
    use_memory: impl FnOnce(HGLOBAL) -> Option<T>,
) -> Option<T> {
    let mut medium = unsafe { data.GetData(&request(format)) }.ok()?;
    let result = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        // SAFETY: the medium says which union member is set.
        use_memory(unsafe { medium.u.hGlobal })
    } else {
        None
    };
    unsafe { ReleaseStgMedium(&mut medium) };
    result
}

fn bytes(data: &IDataObject, format: u16) -> Option<Vec<u8>> {
    with_global(data, format, |memory| unsafe {
        let start = GlobalLock(memory);
        if start.is_null() {
            return None;
        }
        let copy = std::slice::from_raw_parts(start.cast::<u8>(), GlobalSize(memory)).to_vec();
        let _ = GlobalUnlock(memory);
        Some(copy)
    })
}

fn wide_string(data: &IDataObject, format: u16) -> Option<String> {
    let units: Vec<u16> = bytes(data, format)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect();
    let text = String::from_utf16_lossy(&units);
    (!text.trim().is_empty()).then_some(text)
}

fn files(data: &IDataObject) -> Option<Vec<PathBuf>> {
    with_global(data, CF_HDROP.0, |memory| {
        let drop = HDROP(memory.0);
        let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
        let paths: Vec<PathBuf> = (0..count)
            .filter_map(|index| {
                let length = unsafe { DragQueryFileW(drop, index, None) } as usize;
                let mut buffer = vec![0u16; length + 1];
                let written = unsafe { DragQueryFileW(drop, index, Some(&mut buffer)) } as usize;
                (written > 0).then(|| {
                    use std::os::windows::ffi::OsStringExt;
                    PathBuf::from(std::ffi::OsString::from_wide(&buffer[..written]))
                })
            })
            .collect();
        (!paths.is_empty()).then_some(paths)
    })
}

fn is_temporary(path: &Path) -> bool {
    let full =
        |path: &Path| std::fs::canonicalize(path).map(|path| path.to_string_lossy().to_lowercase());
    match (full(path), full(&std::env::temp_dir())) {
        (Ok(path), Ok(temporary)) => path.starts_with(&format!(r"{temporary}\")),
        _ => false,
    }
}

/// A new folder for files that are about to become Yeet's own copies.
fn staging_folder() -> PathBuf {
    std::env::temp_dir()
        .join("yeet")
        .join("incoming")
        .join(uuid::Uuid::new_v4().to_string())
}

fn stage_copies(paths: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let staging = staging_folder();
    std::fs::create_dir_all(&staging).ok()?;
    let copies: Option<Vec<_>> = paths
        .iter()
        .map(|path| {
            let copy = staging.join(path.file_name()?);
            // Two sources of the same name stay references.
            if copy.exists() {
                return None;
            }
            yeet::model::copy_tree(path, &copy).ok()?;
            Some(copy)
        })
        .collect();
    if copies.is_none() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    copies
}

/// A file name a source supplied, reduced to something that stays where it is
/// put.
fn safe_name(name: &str) -> Option<String> {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_end_matches([' ', '.']);
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

/// `folder\name` as a relative path that cannot leave the staging folder.
fn safe_relative(name: &str) -> Option<PathBuf> {
    let parts: Option<Vec<_>> = name.split(['\\', '/']).map(safe_name).collect();
    parts.map(|parts| parts.into_iter().collect())
}

fn write_contents(data: &IDataObject, index: i32, size: Option<u64>, to: &Path) -> Option<()> {
    let format = FORMATETC {
        lindex: index,
        tymed: (TYMED_ISTREAM.0 | TYMED_HGLOBAL.0) as u32,
        ..request(registered("FileContents"))
    };
    let mut medium = unsafe { data.GetData(&format) }.ok()?;
    let written = (|| {
        let mut file = std::fs::File::create(to).ok()?;
        if medium.tymed == TYMED_ISTREAM.0 as u32 {
            // SAFETY: the medium says which union member is set.
            let stream = unsafe { medium.u.pstm.as_ref() }?;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let mut read = 0u32;
                let result = unsafe {
                    stream.Read(
                        buffer.as_mut_ptr().cast(),
                        buffer.len() as u32,
                        Some(&mut read),
                    )
                };
                result.ok().ok()?;
                if read == 0 {
                    return Some(());
                }
                file.write_all(&buffer[..read as usize]).ok()?;
            }
        }
        if medium.tymed != TYMED_HGLOBAL.0 as u32 {
            return None;
        }
        // SAFETY: as above.
        unsafe {
            let memory = medium.u.hGlobal;
            let start = GlobalLock(memory);
            if start.is_null() {
                return None;
            }
            let held = GlobalSize(memory);
            let length = size.map_or(held, |size| (size as usize).min(held));
            let result = file
                .write_all(std::slice::from_raw_parts(start.cast::<u8>(), length))
                .ok();
            let _ = GlobalUnlock(memory);
            result
        }
    })();
    unsafe { ReleaseStgMedium(&mut medium) };
    if written.is_none() {
        let _ = std::fs::remove_file(to);
    }
    written
}

/// Save the virtual files a data object describes, and return the top-level
/// files and folders that resulted.
fn virtual_files(data: &IDataObject) -> Option<Vec<PathBuf>> {
    let group = bytes(data, registered("FileGroupDescriptorW"))?;
    let count = u32::from_le_bytes(group.get(..4)?.try_into().ok()?) as usize;
    // A link drag also describes a shortcut file; the URL says more.
    let skip_shortcuts = offers(data, registered("UniformResourceLocatorW"));
    let staging = staging_folder();
    let size_of_entry = std::mem::size_of::<FILEDESCRIPTORW>();
    let mut tops: Vec<PathBuf> = Vec::new();
    for index in 0..count {
        let start = 4 + index * size_of_entry;
        let entry = group.get(start..start + size_of_entry)?;
        // SAFETY: the slice holds a whole descriptor, at any alignment.
        let entry = unsafe { std::ptr::read_unaligned(entry.as_ptr().cast::<FILEDESCRIPTORW>()) };
        let flags = entry.dwFlags;
        let attributes = entry.dwFileAttributes;
        let name = entry.cFileName;
        let length = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        let Some(relative) = safe_relative(&String::from_utf16_lossy(&name[..length])) else {
            continue;
        };
        if skip_shortcuts
            && relative
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("url"))
        {
            continue;
        }
        let path = staging.join(&relative);
        let is_folder =
            flags & FD_ATTRIBUTES.0 as u32 != 0 && attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        let saved = if is_folder {
            std::fs::create_dir_all(&path).ok()
        } else {
            let size = (flags & FD_FILESIZE.0 as u32 != 0)
                .then(|| (u64::from(entry.nFileSizeHigh) << 32) | u64::from(entry.nFileSizeLow));
            path.parent()
                .and_then(|parent| std::fs::create_dir_all(parent).ok())
                .and_then(|()| write_contents(data, i32::try_from(index).ok()?, size, &path))
        };
        if saved.is_some()
            && let Some(top) = relative.components().next()
        {
            let top = staging.join(top);
            if !tops.contains(&top) {
                tops.push(top);
            }
        }
    }
    (!tops.is_empty()).then_some(tops)
}

/// Put a BMP file header in front of a device-independent bitmap.
fn bitmap_file(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |at: usize| {
        dib.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let header = u32_at(0)? as usize;
    if header < 40 {
        return None;
    }
    let bits = u16::from_le_bytes([*dib.get(14)?, *dib.get(15)?]);
    let compression = u32_at(16)?;
    let used = u32_at(32)? as usize;
    // BI_BITFIELDS keeps its three masks after a plain 40-byte header.
    let masks = if header == 40 && compression == 3 {
        12
    } else {
        0
    };
    let colors = match used {
        0 if bits <= 8 => 1usize << bits,
        used => used,
    };
    let pixels = 14usize
        .checked_add(header)?
        .checked_add(masks)?
        .checked_add(colors.checked_mul(4)?)?;
    let total = u32::try_from(dib.len() + 14).ok()?;
    let mut file = Vec::with_capacity(total as usize);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&total.to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&u32::try_from(pixels).ok()?.to_le_bytes());
    file.extend_from_slice(dib);
    Some(file)
}

/// Text comes before pictures: a word processor offers both, and means text.
pub fn read(data: &IDataObject) -> Option<Incoming> {
    if let Some(files) = files(data) {
        // A browser dragging a picture, or an archiver, hands over files it
        // has just written to the temporary folder and removes them later, so
        // keep a copy. Explorer's own drags carry a shell ID list.
        if !offers(data, registered("Shell IDList Array"))
            && files.iter().all(|path| is_temporary(path))
            && let Some(copies) = stage_copies(&files)
        {
            return Some(Incoming::Copies(copies));
        }
        return Some(Incoming::Files(files));
    }
    if let Some(copies) = virtual_files(data) {
        return Some(Incoming::Copies(copies));
    }
    if let Some(link) = wide_string(data, registered("UniformResourceLocatorW")) {
        return Some(Incoming::Link(link));
    }
    if let Some(text) = wide_string(data, CF_UNICODETEXT.0) {
        return Some(Incoming::Text(text.replace("\r\n", "\n")));
    }
    if let Some(png) = bytes(data, registered("PNG")) {
        return Some(Incoming::Image(png));
    }
    bytes(data, CF_DIBV5.0)
        .or_else(|| bytes(data, CF_DIB.0))
        .and_then(|dib| bitmap_file(&dib))
        .or_else(|| gdi_bitmap(data))
        .map(Incoming::Image)
}

fn set_bytes(data: &IDataObject, format: u16, contents: &[u8]) -> windows::core::Result<()> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, contents.len())?;
        let start = GlobalLock(memory);
        if start.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(contents.as_ptr(), start.cast::<u8>(), contents.len());
        let _ = GlobalUnlock(memory);
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: memory },
            pUnkForRelease: ManuallyDrop::new(None),
        };
        // The data object owns the memory from here.
        data.SetData(&request(format), &medium, true)
    }
}

fn utf16_bytes(units: impl Iterator<Item = u16>) -> Vec<u8> {
    units.flat_map(u16::to_le_bytes).collect()
}

/// The `DROPFILES` block that `CF_HDROP` carries.
fn drop_files(paths: &[PathBuf]) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;

    let header = std::mem::size_of::<DROPFILES>() as u32;
    let mut block = Vec::new();
    block.extend_from_slice(&header.to_le_bytes());
    block.extend_from_slice(&[0; 12]); // drop point and non-client flag
    block.extend_from_slice(&1u32.to_le_bytes()); // wide characters
    for path in paths {
        block.extend(utf16_bytes(
            path.as_os_str().encode_wide().chain(std::iter::once(0)),
        ));
    }
    block.extend_from_slice(&[0; 2]);
    block
}

fn data_object(paths: &[PathBuf], text: Option<&str>) -> windows::core::Result<IDataObject> {
    // An empty shell data object stores whatever formats it is given.
    let data: IDataObject = unsafe { SHCreateDataObject(None, None, None::<&IDataObject>) }?;
    if !paths.is_empty() {
        set_bytes(&data, CF_HDROP.0, &drop_files(paths))?;
    }
    if let Some(text) = text {
        let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        set_bytes(
            &data,
            CF_UNICODETEXT.0,
            &utf16_bytes(text.encode_utf16().chain(std::iter::once(0))),
        )?;
    }
    Ok(data)
}

/// Show the file's own thumbnail or icon under the pointer.
fn set_drag_image(data: &IDataObject, path: &Path) -> windows::core::Result<()> {
    unsafe {
        let path = HSTRING::from(path.as_os_str());
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
        let bitmap = factory.GetImage(SIZE { cx: 96, cy: 96 }, SIIGBF_RESIZETOFIT)?;
        let mut measured = BITMAP::default();
        GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&raw mut measured).cast()),
        );
        let image = SHDRAGIMAGE {
            sizeDragImage: SIZE {
                cx: measured.bmWidth,
                cy: measured.bmHeight,
            },
            ptOffset: POINT {
                x: measured.bmWidth / 2,
                y: measured.bmHeight,
            },
            hbmpDragImage: bitmap,
            crColorKey: COLORREF(u32::MAX),
        };
        let stored = CoCreateInstance::<_, IDragSourceHelper>(
            &CLSID_DragDropHelper,
            None,
            CLSCTX_INPROC_SERVER,
        )
        .and_then(|helper| helper.InitializeFromBitmap(&image, data));
        // On success the helper owns the bitmap.
        if stored.is_err() {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
        stored
    }
}

fn effect_value(data: &IDataObject, format: &str) -> Option<DROPEFFECT> {
    let value = bytes(data, registered(format))?;
    let value = value.get(..4)?;
    Some(DROPEFFECT(u32::from_le_bytes([
        value[0], value[1], value[2], value[3],
    ])))
}

/// Run a drag of the given files until the user drops or cancels it, and report
/// whether a target took them.
///
/// Yeet never deletes anything afterwards: Explorer performs its own moves, and
/// a target that asks the source to delete gets a copy instead.
pub fn drag_out(
    window: &gtk::Window,
    paths: &[PathBuf],
    text: Option<&str>,
    allow_move: bool,
) -> windows::core::Result<bool> {
    let Some(hwnd) = hwnd_of(window) else {
        return Ok(false);
    };
    let data = data_object(paths, text)?;
    if let Some(first) = paths.first()
        && let Err(error) = set_drag_image(&data, first)
    {
        eprintln!("yeet: dragging without an image: {error}");
    }
    let allowed = if allow_move {
        DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0)
    } else {
        DROPEFFECT_COPY
    };
    // GTK captured the mouse on the press; the drag loop needs it.
    let _ = unsafe { ReleaseCapture() };
    let result = unsafe { SHDoDragDrop(Some(hwnd), &data, None::<&IDropSource>, allowed) };
    // The drag loop swallowed the button release that GDK is waiting for. Send
    // one from outside the window so that no button under it is clicked.
    let outside = LPARAM(0xC000_C000_u32 as isize);
    let _ = unsafe { PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), outside) };
    let effect = result?;
    // Explorer reports an optimized move as "none" here and records what it did
    // on the data object instead.
    let performed = effect != DROPEFFECT_NONE
        || ["Logical Performed DropEffect", "Performed DropEffect"]
            .into_iter()
            .filter_map(|format| effect_value(&data, format))
            .any(|effect| effect != DROPEFFECT_NONE);
    Ok(performed)
}

/// Offer files (and their paths or text) to whatever pastes next.
pub fn copy_to_clipboard(paths: &[PathBuf], text: Option<&str>) -> windows::core::Result<()> {
    let data = data_object(paths, text)?;
    unsafe {
        OleSetClipboard(&data)?;
        // Keep the contents after Yeet quits.
        OleFlushClipboard()
    }
}

/// Password managers mark secrets with these formats to keep them out of
/// clipboard history and monitors.
pub fn clipboard_is_private() -> bool {
    let Ok(data) = (unsafe { OleGetClipboard() }) else {
        return false;
    };
    offers(
        &data,
        registered("ExcludeClipboardContentFromMonitorProcessing"),
    ) || offers(&data, registered("Clipboard Viewer Ignore"))
        || effect_value(&data, "CanIncludeInClipboardHistory") == Some(DROPEFFECT_NONE)
}

pub fn read_clipboard() -> Option<Incoming> {
    read(&unsafe { OleGetClipboard() }.ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::CreateBitmap;

    fn initialize() {
        // Fails harmlessly when the thread is already initialized.
        let _ = unsafe { windows::Win32::System::Ole::OleInitialize(None) };
    }

    #[test]
    fn files_round_trip_through_the_formats_other_applications_read() {
        initialize();
        let paths = vec![
            PathBuf::from(r"C:\Users\test\a file.txt"),
            PathBuf::from(r"D:\日本語 (テスト)\資料.pdf"),
        ];
        let data = data_object(&paths, Some("ignored when files exist")).unwrap();
        assert!(offers(&data, CF_HDROP.0));
        assert_eq!(read(&data), Some(Incoming::Files(paths)));
    }

    #[test]
    fn text_keeps_its_lines() {
        initialize();
        let data = data_object(&[], Some("first\nsecond 🍵")).unwrap();
        assert_eq!(read(&data), Some(Incoming::Text("first\nsecond 🍵".into())));
    }

    #[test]
    fn a_device_bitmap_becomes_a_bitmap_file() {
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&1i32.to_le_bytes());
        dib.extend_from_slice(&1i32.to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.resize(40, 0);
        dib.extend_from_slice(&[1, 2, 3, 0]);

        let file = bitmap_file(&dib).unwrap();

        assert_eq!(&file[..2], b"BM");
        assert_eq!(file[10..14], 54u32.to_le_bytes());
        assert_eq!(file.len(), 14 + dib.len());
    }

    #[test]
    fn supplied_names_stay_inside_the_staging_folder() {
        assert_eq!(
            safe_relative(r"photos\a?.png"),
            Some(PathBuf::from(r"photos\a_.png"))
        );
        assert_eq!(safe_relative(r"..\..\evil.exe"), None);
        assert_eq!(safe_relative(r"C:\x"), Some(PathBuf::from(r"C_\x")));
        assert_eq!(safe_relative(r"\\server\x"), None);
    }

    #[test]
    fn virtual_files_are_saved_under_their_own_names() {
        initialize();
        let data: IDataObject =
            unsafe { SHCreateDataObject(None, None, None::<&IDataObject>) }.unwrap();
        let entry_size = std::mem::size_of::<FILEDESCRIPTORW>();
        let mut group = 1u32.to_le_bytes().to_vec();
        group.resize(4 + entry_size, 0);
        let name_at = 4 + std::mem::offset_of!(FILEDESCRIPTORW, cFileName);
        let name = utf16_bytes("添付.txt".encode_utf16());
        group[name_at..name_at + name.len()].copy_from_slice(&name);
        set_bytes(&data, registered("FileGroupDescriptorW"), &group).unwrap();
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, 5).unwrap();
            std::ptr::copy_nonoverlapping(b"hello".as_ptr(), GlobalLock(memory).cast(), 5);
            let _ = GlobalUnlock(memory);
            let format = FORMATETC {
                lindex: 0,
                ..request(registered("FileContents"))
            };
            let medium = STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: memory },
                pUnkForRelease: ManuallyDrop::new(None),
            };
            data.SetData(&format, &medium, true).unwrap();
        }

        let Some(Incoming::Copies(saved)) = read(&data) else {
            panic!("the virtual file was not read");
        };
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].file_name().unwrap(), "添付.txt");
        assert!(std::fs::read(&saved[0]).unwrap().starts_with(b"hello"));
        std::fs::remove_dir_all(saved[0].parent().unwrap()).unwrap();
    }

    #[test]
    fn a_gdi_bitmap_is_read_as_an_image() {
        initialize();
        let data: IDataObject =
            unsafe { SHCreateDataObject(None, None, None::<&IDataObject>) }.unwrap();
        let pixels = [0x40u8; 2 * 2 * 4];
        let medium = STGMEDIUM {
            tymed: TYMED_GDI.0 as u32,
            u: STGMEDIUM_0 {
                hBitmap: unsafe { CreateBitmap(2, 2, 1, 32, Some(pixels.as_ptr().cast())) },
            },
            pUnkForRelease: ManuallyDrop::new(None),
        };
        unsafe { data.SetData(&gdi_request(), &medium, true) }.unwrap();

        assert!(has_content(&data));
        let Some(Incoming::Image(file)) = read(&data) else {
            panic!("the bitmap was not read");
        };
        assert_eq!(&file[..2], b"BM");
        assert_eq!(file.len(), 14 + 40 + pixels.len());
    }

    #[test]
    fn temporary_files_from_other_programs_are_copied_first() {
        initialize();
        let folder = tempfile::tempdir().unwrap();
        let image = folder.path().join("pic.png");
        std::fs::write(&image, b"png").unwrap();
        assert!(is_temporary(&image));
        assert!(!is_temporary(&std::env::current_exe().unwrap()));
        let staged = stage_copies(std::slice::from_ref(&image)).unwrap();
        std::fs::remove_file(&image).unwrap();
        assert_eq!(std::fs::read(&staged[0]).unwrap(), b"png");
        std::fs::remove_dir_all(staged[0].parent().unwrap()).unwrap();
    }
    #[test]
    fn a_source_that_only_moves_is_refused() {
        assert_eq!(choose_effect(DROPEFFECT_MOVE), DROPEFFECT_NONE);
        assert_eq!(
            choose_effect(DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0)),
            DROPEFFECT_COPY
        );
        assert_eq!(choose_effect(DROPEFFECT_LINK), DROPEFFECT_LINK);
    }
}
