//! Follow shelf references on Windows, never copies.
//!
//! A directory monitor holds its folder open, and Windows then refuses to
//! rename, move or delete any folder above it. Yeet therefore keeps nothing
//! open: it remembers each original's file ID and looks once a second. The ID
//! also answers where a renamed or moved file went.

use super::{Ui, preview::is_image, removal::RemovalState, rows::invalidate_thumbnail};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    ExtendedFileIdType, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_128,
    FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_ID_INFO, FILE_ID_TYPE, FILE_NAME_NORMALIZED,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo, FileIdType, GetDriveTypeW,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, OpenFileById,
};
use windows::core::{HSTRING, PCWSTR};
use yeet::model::{ShelfItem, simplified_path};

#[derive(Default)]
pub(super) struct Originals {
    files: HashMap<PathBuf, Original>,
    /// Identities of files that moved, for the paths the shelf is about to
    /// store. Reading the new path only then would miss a second move.
    moved: HashMap<PathBuf, Seen>,
    recovering: HashSet<PathBuf>,
    /// The recovering originals that are back where they were.
    returned: HashSet<PathBuf>,
    watching: bool,
}

#[derive(Default)]
struct Original {
    seen: Option<Seen>,
    /// Missing on the previous look. A save that replaces the file can be seen
    /// halfway, so one look is not enough to drop an item.
    missing: bool,
}

#[derive(Clone, Copy)]
struct Seen {
    id: Option<FileId>,
    created: Option<SystemTime>,
    modified: Option<SystemTime>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileId {
    volume: u64,
    file: [u8; 16],
}

#[derive(Default)]
struct Look {
    changes: HashMap<PathBuf, Option<PathBuf>>,
    redraw: bool,
    recovery: bool,
}

fn open_to_query(path: &Path) -> io::Result<File> {
    File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
}

fn file_id(file: &File) -> Option<FileId> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the handle is open and `info` matches the requested class.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .ok()?;
    Some(FileId {
        volume: info.VolumeSerialNumber,
        file: info.FileId.Identifier,
    })
}

impl Seen {
    fn read(path: &Path) -> io::Result<Self> {
        let file = open_to_query(path)?;
        let metadata = file.metadata()?;
        Ok(Self {
            id: file_id(&file),
            created: metadata.created().ok(),
            modified: metadata.modified().ok(),
        })
    }

    fn same_file(&self, other: &Self) -> bool {
        self.id == other.id && (self.id.is_some() || self.created == other.created)
    }
}

/// Where the file with this ID is now, if it still exists.
fn locate(id: FileId, near: &Path) -> Option<PathBuf> {
    // Any handle on the same volume tells Windows where to look.
    let volume = open_to_query(near.ancestors().last()?).ok()?;
    let narrow = id.file[8..].iter().all(|byte| *byte == 0);
    let kind: FILE_ID_TYPE = if narrow {
        FileIdType
    } else {
        ExtendedFileIdType
    };
    let descriptor = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: kind,
        Anonymous: if narrow {
            let mut low = [0; 8];
            low.copy_from_slice(&id.file[..8]);
            FILE_ID_DESCRIPTOR_0 {
                FileId: i64::from_le_bytes(low),
            }
        } else {
            FILE_ID_DESCRIPTOR_0 {
                ExtendedFileId: FILE_ID_128 {
                    Identifier: id.file,
                },
            }
        },
    };
    // SAFETY: the volume handle and descriptor outlive the call.
    let handle = unsafe {
        OpenFileById(
            HANDLE(volume.as_raw_handle()),
            &descriptor,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAG_BACKUP_SEMANTICS,
        )
    }
    .ok()?;
    // SAFETY: a handle just opened, owned by nothing else.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let mut buffer = vec![0u16; 32 * 1024];
    let length = unsafe {
        GetFinalPathNameByHandleW(
            HANDLE(handle.as_raw_handle()),
            &mut buffer,
            FILE_NAME_NORMALIZED,
        )
    } as usize;
    if length == 0 || length >= buffer.len() {
        return None;
    }
    let path = simplified_path(PathBuf::from(OsString::from_wide(&buffer[..length])));
    (file_id(&open_to_query(&path).ok()?)? == id).then_some(path)
}

/// Never hand out a path into the Recycle Bin.
fn in_recycle_bin(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str().eq_ignore_ascii_case("$Recycle.Bin"))
}

/// The names editors give the previous version while they save a new one.
fn is_leftover(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    name.starts_with('~')
        || name.ends_with('~')
        || [".tmp", ".temp", ".bak", ".old", ".orig"]
            .into_iter()
            .any(|suffix| name.ends_with(suffix))
}

/// Looking at an unreachable share can block for many seconds, so network
/// originals are only checked when they are used.
fn is_remote(path: &Path) -> bool {
    const DRIVE_REMOTE: u32 = 4;
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    if root.as_os_str().to_string_lossy().starts_with(r"\\") {
        return true;
    }
    let root = HSTRING::from(root.as_os_str());
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
}

impl Original {
    fn new(path: &Path) -> Self {
        Self {
            seen: Seen::read(path).ok(),
            missing: false,
        }
    }

    /// `None`: nothing to do. `Some(None)`: the item is gone.
    fn look(&mut self, path: &Path, redraw: &mut bool) -> Option<Option<PathBuf>> {
        match Seen::read(path) {
            Ok(now) => {
                self.missing = false;
                let before = self.seen.replace(now)?;
                if before.same_file(&now) {
                    if before.modified != now.modified && is_image(path) {
                        invalidate_thumbnail(path);
                        *redraw = true;
                    }
                    return None;
                }
                // Another file has the name now: either an editor saved over
                // it, or the original was renamed and the name reused.
                invalidate_thumbnail(path);
                let moved = before
                    .id
                    .and_then(|id| locate(id, path))
                    .filter(|to| to != path && !is_leftover(to));
                Some(match moved {
                    Some(to) if in_recycle_bin(&to) => None,
                    Some(to) => Some(to),
                    None => Some(path.to_owned()),
                })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // A drive that was unplugged has not lost its files.
                if !path.ancestors().last().is_some_and(Path::exists) {
                    return None;
                }
                let waited = std::mem::replace(&mut self.missing, true);
                let moved = self
                    .seen
                    .and_then(|seen| seen.id)
                    .and_then(|id| locate(id, path));
                match moved {
                    Some(to) if in_recycle_bin(&to) => Some(None),
                    Some(to) if !is_leftover(&to) || waited => Some(Some(to)),
                    _ if waited => Some(None),
                    _ => None,
                }
            }
            // A permission or sharing error doesn't imply deletion.
            Err(_) => None,
        }
    }
}

impl Originals {
    pub(super) fn sync(&mut self, ui: &Rc<Ui>, items: &[ShelfItem]) {
        let paths: HashSet<_> = items
            .iter()
            .filter(|item| !item.managed && !is_remote(&item.path))
            .map(|item| item.path.as_path())
            .collect();
        self.recovering = ui
            .removals
            .borrow()
            .iter()
            .flat_map(|entry| entry.waiting_items().map(|item| item.path.clone()))
            .filter(|path| !is_remote(path))
            .collect();
        self.returned.retain(|path| self.recovering.contains(path));
        self.track(paths);
        if !self.watching && !self.is_idle() {
            self.watching = true;
            ui.watch_originals();
        }
    }

    /// Track exactly these originals.
    fn track(&mut self, paths: HashSet<&Path>) {
        self.files.retain(|path, _| {
            let keep = paths.contains(path.as_path());
            if !keep {
                invalidate_thumbnail(path);
            }
            keep
        });
        for (path, seen) in std::mem::take(&mut self.moved) {
            if paths.contains(path.as_path()) {
                let original = Original {
                    seen: Some(seen),
                    missing: false,
                };
                self.files.insert(path, original);
            }
        }
        for path in paths {
            self.files
                .entry(path.to_owned())
                .or_insert_with(|| Original::new(path));
        }
    }

    fn is_idle(&self) -> bool {
        self.files.is_empty() && self.recovering.is_empty()
    }

    fn look(&mut self) -> Look {
        let mut look = Look::default();
        for (path, original) in &mut self.files {
            let before = original.seen;
            if let Some(change) = original.look(path, &mut look.redraw) {
                invalidate_thumbnail(path);
                if let (Some(to), Some(seen)) = (&change, before)
                    && to != path
                {
                    self.moved.insert(to.clone(), seen);
                }
                look.changes.insert(path.clone(), change);
            }
        }
        let returned: HashSet<_> = self
            .recovering
            .iter()
            .filter(|path| path.exists())
            .cloned()
            .collect();
        if returned != self.returned {
            self.returned = returned;
            look.recovery = true;
        }
        look
    }
}

impl Ui {
    /// Persist where originals went, and keep the lost ones for restoring.
    fn apply_original_changes(self: &Rc<Self>, changes: &HashMap<PathBuf, Option<PathBuf>>) {
        let deduplicate = self.settings.borrow().deduplicate_items;
        let result = self
            .model
            .borrow_mut()
            .update_originals(changes, deduplicate);
        match result {
            Ok(removed) if removed.is_empty() => self.refresh(),
            Ok(removed) => {
                self.remember_removal(removed, RemovalState::OriginalMissing);
                self.refresh();
            }
            Err(error) => eprintln!("yeet: could not update shelf references: {error}"),
        }
    }

    fn watch_originals(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_secs(1), move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            // Drag-end owns the removal and undo record for an accepted move.
            if ui.drag_active.get() {
                return glib::ControlFlow::Continue;
            }
            let look = ui.originals.borrow_mut().look();
            if look.recovery {
                ui.update_recovery();
            }
            if !look.changes.is_empty() {
                ui.apply_original_changes(&look.changes);
            } else if look.redraw {
                ui.refresh();
            }
            let mut originals = ui.originals.borrow_mut();
            if originals.is_idle() {
                originals.watching = false;
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Folder {
        _temporary: tempfile::TempDir,
        path: PathBuf,
    }

    fn folder() -> Folder {
        let temporary = tempfile::tempdir().unwrap();
        let path = simplified_path(temporary.path().canonicalize().unwrap());
        Folder {
            _temporary: temporary,
            path,
        }
    }

    fn watch(path: &Path) -> Originals {
        let mut tracked = Originals::default();
        tracked.files.insert(path.to_owned(), Original::new(path));
        tracked
    }

    fn one(path: &Path, to: Option<&Path>) -> HashMap<PathBuf, Option<PathBuf>> {
        HashMap::from([(path.to_owned(), to.map(Path::to_owned))])
    }

    #[test]
    fn a_renamed_or_moved_file_is_followed() {
        let dir = folder();
        let path = dir.path.join("draft.txt");
        let renamed = dir.path.join("最終版 (1).txt");
        fs::write(&path, "text").unwrap();
        let mut tracked = watch(&path);
        assert!(tracked.look().changes.is_empty());
        fs::rename(&path, &renamed).unwrap();
        assert_eq!(tracked.look().changes, one(&path, Some(&renamed)));

        let mut tracked = watch(&renamed);
        let moved = dir.path.join("sent/final.txt");
        fs::create_dir(dir.path.join("sent")).unwrap();
        fs::rename(&renamed, &moved).unwrap();
        assert_eq!(tracked.look().changes, one(&renamed, Some(&moved)));
    }

    #[test]
    fn folders_above_a_shelved_file_can_still_be_renamed() {
        let dir = folder();
        let path = dir.path.join("project/draft/April/report.txt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "text").unwrap();
        let mut tracked = watch(&path);
        tracked.look();
        fs::rename(dir.path.join("project"), dir.path.join("archive")).unwrap();
        let moved = dir.path.join("archive/draft/April/report.txt");
        assert_eq!(tracked.look().changes, one(&path, Some(&moved)));
    }

    #[test]
    fn a_save_that_replaces_the_file_keeps_the_path() {
        let dir = folder();
        let path = dir.path.join("letter.docx");
        fs::write(&path, "before").unwrap();
        let mut tracked = watch(&path);

        // Office: keep the old file aside, move the new one in, then clean up.
        fs::write(dir.path.join("new"), "after").unwrap();
        fs::rename(&path, dir.path.join("~WRL0001.tmp")).unwrap();
        fs::rename(dir.path.join("new"), &path).unwrap();
        fs::remove_file(dir.path.join("~WRL0001.tmp")).unwrap();
        assert_eq!(tracked.look().changes, one(&path, Some(&path)));

        // An editor that leaves the backup behind.
        fs::rename(&path, dir.path.join("letter.docx.bak")).unwrap();
        fs::write(&path, "again").unwrap();
        assert_eq!(tracked.look().changes, one(&path, Some(&path)));
        assert!(tracked.look().changes.is_empty());
    }

    #[test]
    fn renaming_then_reusing_the_old_name_follows_the_original() {
        let dir = folder();
        let path = dir.path.join("summary.txt");
        let renamed = dir.path.join("outgoing.txt");
        fs::write(&path, "send this").unwrap();
        let mut tracked = watch(&path);
        fs::rename(&path, &renamed).unwrap();
        fs::write(&path, "unrelated").unwrap();
        assert_eq!(tracked.look().changes, one(&path, Some(&renamed)));
    }

    #[test]
    fn a_second_move_before_the_shelf_is_saved_is_followed() {
        let dir = folder();
        let first = dir.path.join("draft.txt");
        let second = dir.path.join("revision.txt");
        let third = dir.path.join("final.txt");
        fs::write(&first, "original").unwrap();
        let mut tracked = watch(&first);
        fs::rename(&first, &second).unwrap();
        assert_eq!(tracked.look().changes, one(&first, Some(&second)));

        // Moved on, and the name reused, before the shelf stored it.
        fs::rename(&second, &third).unwrap();
        fs::write(&second, "another file").unwrap();
        tracked.track(HashSet::from([second.as_path()]));
        assert_eq!(tracked.look().changes, one(&second, Some(&third)));
    }

    #[test]
    fn a_deleted_file_is_dropped_on_the_second_look() {
        let dir = folder();
        let path = dir.path.join("original");
        fs::write(&path, "text").unwrap();
        let mut tracked = watch(&path);
        fs::remove_file(&path).unwrap();
        assert!(tracked.look().changes.is_empty());
        assert_eq!(tracked.look().changes, one(&path, None));
    }

    #[test]
    fn a_missing_drive_is_not_a_deletion() {
        let Some(letter) = ('D'..='Z').find(|letter| !Path::new(&format!(r"{letter}:\")).exists())
        else {
            return;
        };
        let path = PathBuf::from(format!(r"{letter}:\photos\one.png"));
        let mut tracked = watch(&path);
        assert!(tracked.look().changes.is_empty());
        assert!(tracked.look().changes.is_empty());
    }

    #[test]
    fn the_recycle_bin_and_editor_leftovers_are_recognised() {
        assert!(in_recycle_bin(Path::new(
            r"C:\$RECYCLE.BIN\S-1-5-21\$R1.txt"
        )));
        assert!(!in_recycle_bin(Path::new(r"C:\Recycle\x.txt")));
        for name in ["~WRL1.tmp", "a.txt~", "a.BAK", "x~RF1a2b.TMP"] {
            assert!(is_leftover(Path::new(name)), "{name}");
        }
        assert!(!is_leftover(Path::new("report.txt")));
    }
}
