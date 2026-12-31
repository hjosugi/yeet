//! Follow shelf references, never copies. One directory monitor covers all
//! its children. Coalesce editor saves and bulk moves before changing rows.
use super::{Ui, preview::is_image, removal::RemovalState, rows::invalidate_thumbnail};
use gio::{FileMonitorEvent as Event, prelude::*};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use yeet::model::ShelfItem;

#[derive(Default)]
pub(super) struct Originals {
    folders: HashMap<PathBuf, gio::FileMonitor>,
    files: HashMap<PathBuf, Original>,
    recovering: HashSet<PathBuf>,
    pending: HashMap<PathBuf, Change>,
}

#[derive(Default)]
struct Change {
    departed: bool,
    destination: Option<PathBuf>,
}

// Moving a grandparent does not produce an event in its nested directories.
// Share watches up to the home, temporary directory or volume root.
fn watched_folders<'a>(paths: impl IntoIterator<Item = &'a Path>) -> HashSet<&'a Path> {
    let mut folders = HashSet::new();
    let home = glib::home_dir();
    let temp = glib::tmp_dir();
    for path in paths {
        for dir in path.ancestors().skip(1) {
            if !folders.insert(dir)
                || dir == home
                || dir == temp
                || dir.parent().and_then(Path::parent).is_none()
            {
                break;
            }
        }
    }
    folders
}

impl Originals {
    pub(super) fn sync(&mut self, ui: &Rc<Ui>, items: &[ShelfItem]) {
        let paths: HashSet<_> = items
            .iter()
            .filter(|i| !i.managed)
            .map(|i| i.path.as_path())
            .collect();
        self.recovering = ui
            .removals
            .borrow()
            .iter()
            .flat_map(|entry| entry.waiting_items().map(|i| i.path.clone()))
            .collect();
        let folders = watched_folders(
            paths
                .iter()
                .copied()
                .chain(self.recovering.iter().map(PathBuf::as_path)),
        );
        self.folders.retain(|p, _| folders.contains(p.as_path()));
        self.files.retain(|p, _| {
            let keep = paths.contains(p.as_path());
            if !keep {
                invalidate_thumbnail(p);
            }
            keep
        });
        self.pending
            .retain(|p, _| paths.contains(p.as_path()) || self.recovering.contains(p));
        for folder in folders {
            if self.folders.contains_key(folder) {
                continue;
            }
            let Ok(monitor) = gio::File::for_path(folder)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            else {
                // Unwatchable filesystems still get checked at transfer time.
                continue;
            };
            let weak = Rc::downgrade(ui);
            monitor.connect_changed(move |_, file, other, event| {
                if !matches!(
                    event,
                    Event::Deleted
                        | Event::ChangesDoneHint
                        | Event::Renamed
                        | Event::Moved
                        | Event::MovedOut
                        | Event::MovedIn
                        | Event::Created
                ) {
                    return;
                }
                if let (Some(ui), Some(path)) = (weak.upgrade(), file.path()) {
                    if event == Event::ChangesDoneHint && !is_image(&path) {
                        return;
                    }
                    let mut originals = ui.originals.borrow_mut();
                    let first = originals.pending.is_empty();
                    originals.changed(path, other.and_then(|f| f.path()), event);
                    if first && !originals.pending.is_empty() {
                        ui.schedule_originals_update();
                    }
                }
            });
            self.folders.insert(folder.to_owned(), monitor);
        }
        for path in paths {
            if path.parent().is_some_and(|p| self.folders.contains_key(p)) {
                self.files
                    .entry(path.to_owned())
                    .or_insert_with(|| Original::new(path));
            }
        }
    }

    fn changed(&mut self, path: PathBuf, target: Option<PathBuf>, event: Event) {
        let departed = matches!(
            event,
            Event::Deleted | Event::Renamed | Event::Moved | Event::MovedOut
        );
        if departed && self.folders.contains_key(&path) {
            for file in self
                .files
                .keys()
                .filter(|p| *p != &path && p.starts_with(&path))
            {
                let change = self.pending.entry(file.clone()).or_default();
                change.departed = true;
                if let Some(to) = &target
                    && let Ok(suffix) = file.strip_prefix(&path)
                {
                    change.destination.get_or_insert_with(|| to.join(suffix));
                }
            }
        }
        // Restoring an entire folder does not create events for its children.
        if !self.recovering.is_empty() {
            for dir in [Some(&path), target.as_ref()].into_iter().flatten() {
                if self.folders.contains_key(dir) {
                    for file in self.recovering.iter().filter(|p| p.starts_with(dir)) {
                        self.pending.entry(file.clone()).or_default();
                    }
                }
            }
        }
        if let Some(to) = &target
            && (self.files.contains_key(to) || self.recovering.contains(to))
        {
            // Atomic save over an existing original. Reopen its new identity.
            self.pending.entry(to.clone()).or_default();
        }
        if self.files.contains_key(&path) || self.recovering.contains(&path) {
            let pending = self.pending.entry(path).or_default();
            if departed {
                pending.departed = true;
                if pending.destination.is_none() {
                    pending.destination = target;
                }
            }
        }
    }

    fn changes(&mut self) -> HashMap<PathBuf, Option<PathBuf>> {
        let mut changes = HashMap::new();
        for (path, change) in self.pending.drain() {
            let Some(original) = self.files.get_mut(&path) else {
                continue;
            };
            // A permission error doesn't imply deletion.
            let Ok(exists) = path.try_exists() else {
                continue;
            };
            invalidate_thumbnail(&path);
            // A rename followed immediately by another file taking the
            // old name must follow the original. A save by atomic rename
            // onto the watched path has no departure event of its own.
            let destination = original.destination(change.destination);
            let next = match destination {
                Some(to) if in_trash(&to) => None,
                Some(to) if to != path => Some(to).filter(|p| p.to_str().is_some() && p.exists()),
                Some(_) if exists => Some(path.clone()),
                None if exists && !change.departed => Some(path.clone()),
                _ => None,
            };
            if exists {
                *original = Original::new(&path);
            }
            changes.insert(path, next);
        }
        changes
    }
}

impl Ui {
    fn schedule_originals_update(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            // Drag-end owns the removal and undo record for an accepted move.
            if ui.drag_active.get() {
                return glib::ControlFlow::Continue;
            }
            ui.update_originals();
            glib::ControlFlow::Break
        });
    }

    fn update_originals(self: &Rc<Self>) {
        let changes = self.originals.borrow_mut().changes();
        self.update_recovery();
        if changes.is_empty() {
            return;
        }
        let deduplicate = self.settings.borrow().deduplicate_items;
        let result = self
            .model
            .borrow_mut()
            .update_originals(&changes, deduplicate);
        match result {
            Ok(removed) if removed.is_empty() => self.refresh(),
            Ok(removed) => {
                self.remember_removal(removed, RemovalState::OriginalMissing);
                self.refresh();
            }
            Err(error) => eprintln!("yeet: could not update shelf references: {error}"),
        }
    }
}

fn in_trash(path: &Path) -> bool {
    // The freedesktop trash may live in XDG_DATA_HOME or on the same
    // volume as the original. Never hand out a path into the wastebasket.
    path.starts_with(glib::user_data_dir().join("Trash/files"))
        || path.ancestors().any(|p| {
            p.ends_with("files")
                && (p
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with(".Trash-"))
                    || p.parent()
                        .and_then(Path::parent)
                        .is_some_and(|d| d.ends_with(".Trash")))
        })
}

#[derive(Default)]
struct Original {
    #[cfg(target_os = "linux")]
    handle: Option<std::fs::File>,
}

#[cfg(target_os = "linux")]
impl Original {
    // inotify omits the destination on moves to unwatched directories.
    // O_PATH identifies the original without reading it or blocking on a
    // FIFO. Don't hold mounts such as external drives open for the shelf.
    fn new(path: &Path) -> Self {
        use rustix::fs::{Mode, OFlags, open};
        use rustix::process::{Resource, getrlimit};
        use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
        use std::sync::OnceLock;
        static LOCAL_DEVICES: OnceLock<HashSet<u64>> = OnceLock::new();
        let local = LOCAL_DEVICES.get_or_init(|| {
            [PathBuf::from("/"), glib::home_dir(), glib::tmp_dir()]
                .into_iter()
                .filter_map(|p| p.metadata().ok().map(|m| m.dev()))
                .collect()
        });
        let handle = open(
            path,
            OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .ok()
        // Reserve descriptor space for GTK, transfers and saving the shelf.
        // On a very large shelf we can still use the monitor's reported path.
        .filter(|fd| {
            getrlimit(Resource::Nofile)
                .current
                .is_none_or(|max| (fd.as_raw_fd() as u64) < max / 2)
        })
        .map(std::fs::File::from)
        .filter(|h| h.metadata().is_ok_and(|m| local.contains(&m.dev())));
        Self { handle }
    }

    fn destination(&self, reported: Option<PathBuf>) -> Option<PathBuf> {
        use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
        let Some(handle) = &self.handle else {
            return reported;
        };
        let path = std::fs::read_link(format!("/proc/self/fd/{}", handle.as_raw_fd()))
            .ok()
            .or(reported)?;
        let original = handle.metadata().ok()?;
        let live = path.symlink_metadata().ok()?;
        (original.dev() == live.dev() && original.ino() == live.ino()).then_some(path)
    }
}

#[cfg(not(target_os = "linux"))]
impl Original {
    fn new(_path: &Path) -> Self {
        Self::default()
    }
    fn destination(&self, reported: Option<PathBuf>) -> Option<PathBuf> {
        reported
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn watch(path: &Path) -> Originals {
        let mut tracked = Originals::default();
        tracked.files.insert(path.to_owned(), Original::new(path));
        tracked
    }

    #[test]
    fn a_save_in_place_keeps_the_path_and_tracks_the_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let path = dir.join("notes");
        fs::write(&path, "before").unwrap();
        let mut tracked = watch(&path);
        let saved = dir.join("save.tmp");
        fs::write(&saved, "after").unwrap();
        fs::rename(&saved, &path).unwrap();
        tracked.changed(saved, Some(path.clone()), Event::Renamed);
        assert_eq!(
            tracked.changes(),
            HashMap::from([(path.clone(), Some(path.clone()))])
        );
        let new = dir.join("校正済み");
        fs::rename(&path, &new).unwrap();
        tracked.changed(path.clone(), Some(new.clone()), Event::Renamed);
        assert_eq!(tracked.changes(), HashMap::from([(path, Some(new))]));
    }

    #[test]
    fn moving_a_grandparent_affects_only_its_descendants_and_rechecks_missing_items() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let parent = dir.join("project");
        let file = parent.join("draft/April/report");
        let unrelated = dir.join("project-copy/report");
        let missing = parent.join("draft/notes");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "send this").unwrap();
        let mut tracked = watch(&file);
        tracked.files.insert(unrelated.clone(), Original::default());
        tracked.recovering.insert(missing.clone());
        let folders = watched_folders([file.as_path(), unrelated.as_path(), missing.as_path()]);
        assert!(folders.contains(dir.as_path()) && folders.contains(parent.as_path()));
        let monitor = gio::File::for_path(&parent)
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .unwrap();
        tracked.folders.insert(parent.clone(), monitor);
        let archive = dir.join("archive");
        fs::rename(&parent, &archive).unwrap();
        tracked.changed(parent.clone(), Some(archive.clone()), Event::Renamed);
        assert!(tracked.pending.contains_key(&missing));
        assert_eq!(
            tracked.changes(),
            HashMap::from([(file, Some(archive.join("draft/April/report")))])
        );
        fs::rename(&archive, &parent).unwrap();
        tracked.changed(archive, Some(parent), Event::Renamed);
        assert!(tracked.pending.contains_key(&missing));
    }

    #[test]
    fn never_hand_out_a_file_from_the_trash() {
        assert!(in_trash(&glib::user_data_dir().join("Trash/files/item")));
        assert!(in_trash(Path::new(
            "/volume/.Trash/1000/files/folder/items"
        )));
        assert!(!in_trash(Path::new("/work/project/files/item")));
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let path = dir.join("bin");
        let trash = dir.join(".Trash-1000/files");
        fs::create_dir_all(&trash).unwrap();
        fs::create_dir(&path).unwrap();
        let mut tracked = watch(&path);
        let target = trash.join("bin");
        fs::rename(&path, &target).unwrap();
        tracked.changed(path.clone(), Some(target), Event::MovedOut);
        assert_eq!(tracked.changes(), HashMap::from([(path, None)]));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unknown_move_destination_uses_the_live_file_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        fs::create_dir(dir.join("out")).unwrap();
        let path = dir.join("original");
        let target = dir.join("out/final");
        fs::write(&path, "test").unwrap();
        let mut tracked = watch(&path);
        fs::rename(&path, dir.join("renaming")).unwrap();
        tracked.changed(path.clone(), Some(dir.join("renaming")), Event::Renamed);
        fs::rename(dir.join("renaming"), &target).unwrap();
        fs::write(dir.join("renaming"), "different file").unwrap();
        assert_eq!(tracked.changes(), HashMap::from([(path, Some(target))]));
    }

    #[test]
    fn renaming_then_reusing_the_old_name_keeps_the_original() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let path = dir.join("summary.txt");
        let renamed = dir.join("outgoing.txt");
        let other = dir.join("cost.txt");
        fs::write(&path, "send this").unwrap();
        fs::write(&other, "unrelated").unwrap();
        let mut tracked = watch(&path);
        fs::rename(&path, &renamed).unwrap();
        tracked.changed(path.clone(), Some(renamed.clone()), Event::Renamed);
        fs::rename(&other, &path).unwrap();
        tracked.changed(other, Some(path.clone()), Event::Renamed);
        assert_eq!(tracked.changes(), HashMap::from([(path, Some(renamed))]));
    }

    #[test]
    fn a_deleted_original_cannot_resolve_to_an_unrelated_path() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("original");
        fs::write(&path, []).unwrap();
        let mut tracked = watch(&path);
        fs::remove_file(&path).unwrap();
        tracked.changed(path.clone(), None, Event::Deleted);
        fs::write(&path, "unrelated").unwrap();
        tracked.changed(path.clone(), None, Event::Created);
        fs::write(tmp.path().join("original (deleted)"), "different file").unwrap();
        assert_eq!(tracked.changes(), HashMap::from([(path, None)]));
    }
}
