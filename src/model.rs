mod captures;

use crate::atomic_file::write_atomic;
use crate::uri::is_web_uri;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use uuid::Uuid;

/// A short-lived undo entry must not grant a different file the previous
/// file's name, pin and selection just because the path was reused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(windows)]
    file_id: Option<(u32, u64)>,
    created: Option<SystemTime>,
}

impl FileIdentity {
    // NTFS can reuse a creation time for a new file of the same name.
    // Query only the identity, including for directories and links.
    #[cfg(windows)]
    fn windows_id(path: &Path) -> Option<(u32, u64)> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            GetFileInformationByHandle,
        };
        let file = fs::File::options()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
            .ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns the handle until after the call. info is a
        // writable, correctly aligned output structure.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Some((info.dwVolumeSerialNumber, index))
    }

    fn read(path: &Path) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let metadata = path.symlink_metadata().ok()?;
        Some(Self {
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            #[cfg(windows)]
            file_id: Self::windows_id(path),
            created: metadata.created().ok(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ShelfItem {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    pub path: PathBuf,
    /// Session-only. A persisted path may be on a different mount at login.
    #[serde(skip)]
    pub original: Option<FileIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub managed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

impl ShelfItem {
    /// A picture can come from the same page as another picture or link.
    /// Only a shortcut uses the address as its content and identity.
    pub fn shortcut_uri(&self) -> Option<&str> {
        self.source_uri.as_deref().filter(|_| self.is_shortcut())
    }

    pub fn link_title(&self) -> Option<&str> {
        self.shortcut_uri()?;
        // Untitled shortcuts, including existing shelves, store a URL
        // excerpt as their name. Don't repeat it or use it as a title.
        let name = self.name.as_deref()?.trim();
        (!name.is_empty() && !is_web_uri(name)).then_some(name)
    }

    fn is_shortcut(&self) -> bool {
        self.managed
            && self
                .path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("url"))
    }

    pub fn is_available(&self) -> bool {
        if self.managed {
            self.path.exists()
        } else {
            self.original.is_some() && FileIdentity::read(&self.path) == self.original
        }
    }

    pub fn display_name(&self) -> String {
        if let Some(link) = self.shortcut_uri() {
            let address = excerpt_line(link, 80);
            return match self.link_title() {
                Some(title) => format!("{title} · {address}"),
                None => address,
            };
        }
        if let Some(name) = &self.name {
            return name.clone();
        }
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// Titles and tooltips may abbreviate a passage. Never shorten the text
/// that goes on the clipboard or the address stored in a shortcut.
pub fn excerpt_line(text: &str, limit: usize) -> String {
    let mut lines = text.lines();
    let mut chars = lines.next().unwrap_or_default().trim_end().chars();
    let mut part = chars.by_ref().take(limit).collect::<String>();
    if chars.next().is_some() || lines.any(|line| !line.trim().is_empty()) {
        part.push('…');
    }
    part
}

const NOTE_TITLE_LIMIT: usize = 64;

// Older shelves omitted the ellipsis. Check a bounded prefix once at load
// time so the restored title also matches the duplicate filter.
fn update_note_title(item: &mut ShelfItem, size: u64) {
    if item.mime_type.as_deref() != Some("text/plain") {
        return;
    }
    let Some(name) = item.name.as_mut() else {
        return;
    };
    if size <= name.len() as u64 || name.chars().count() > NOTE_TITLE_LIMIT {
        return;
    }
    let mut bytes = Vec::new();
    if fs::File::open(&item.path)
        .and_then(|f| f.take(1024).read_to_end(&mut bytes))
        .is_ok()
        && let Some(rest) = String::from_utf8_lossy(&bytes)
            .trim()
            .strip_prefix(name.as_str())
        && !rest.is_empty()
    {
        name.push('…');
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AddReport {
    pub added: usize,
    pub added_ids: Vec<Uuid>,
    pub duplicates: Vec<PathBuf>,
    pub duplicate_ids: Vec<Uuid>,
    pub rejected: usize,
}

impl AddReport {
    fn duplicate(item: &ShelfItem) -> Self {
        Self {
            duplicates: vec![item.path.clone()],
            duplicate_ids: vec![item.id],
            ..Self::default()
        }
    }

    /// A report for a single managed item that either was or was not added.
    pub fn for_added(added: bool) -> Self {
        Self {
            added: usize::from(added),
            ..Self::default()
        }
    }

    pub fn merge(&mut self, other: Self) {
        self.added += other.added;
        self.rejected += other.rejected;
        self.added_ids.extend(other.added_ids);
        for path in other.duplicates {
            if !self.duplicates.contains(&path) {
                self.duplicates.push(path);
            }
        }
        for id in other.duplicate_ids {
            if !self.duplicate_ids.contains(&id) {
                self.duplicate_ids.push(id);
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct ShelfModel {
    items: Vec<ShelfItem>,
    state_path: Option<PathBuf>,
    temporary: bool,
    transfers: HashMap<PathBuf, Transfer>,
}

#[derive(Debug)]
struct Transfer {
    batch: Uuid,
    discarded: bool,
}

/// A single removal, including the original shelf order. Keep the backing
/// files alive while a drop recipient may still be opening them.
#[derive(Debug)]
pub struct RemovedItems(Vec<(usize, ShelfItem)>);

impl RemovedItems {
    pub fn single_index(&self) -> Option<usize> {
        match self.0.as_slice() {
            [(index, _)] => Some(*index),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn items(&self) -> impl ExactSizeIterator<Item = &ShelfItem> {
        self.0.iter().map(|(_, item)| item)
    }

    /// A replacement supersedes the recovery prompt, but re-adding the
    /// original by hand must still let Undo recover its pin.
    pub fn forget_readded(&mut self, paths: &HashSet<&Path>) {
        self.0.retain(|(_, item)| {
            item.managed
                || !paths.contains(item.path.as_path())
                || (item.pinned && item.is_available())
        });
    }
}

impl ShelfModel {
    /// Start empty without replacing the saved shelf on the first edit.
    /// Snippets still need a private backing path while the app is running.
    pub fn temporary(state_path: PathBuf) -> Self {
        Self {
            temporary: true,
            ..Self::empty(state_path)
        }
    }

    pub fn is_temporary(&self) -> bool {
        self.temporary
    }

    /// Keep both shelves intact until the combined state is safely on disk.
    /// Existing rows keep their IDs, and new items appear at the top.
    pub fn resume_saving(&mut self, deduplicate_items: bool) -> io::Result<()> {
        self.resume_saving_with_ids(deduplicate_items).map(drop)
    }

    /// Report changed temporary IDs so the caller can keep a selection on
    /// the same files, even when the surviving rows have different positions.
    pub fn resume_saving_with_ids(
        &mut self,
        deduplicate_items: bool,
    ) -> io::Result<HashMap<Uuid, Uuid>> {
        if !self.temporary {
            return Ok(HashMap::new());
        }
        let path = self.state_path.clone().expect("temporary shelf has a path");
        // Reconcile both sets in one pass. Some saved rows may be duplicates
        // too, if the user allowed duplicates in an earlier session.
        let mut saved = Self::load_with_deduplication(path, false)?;
        let start = saved.items.len();
        saved.items.extend(self.items.iter().cloned());
        ensure_unique_ids(&mut saved.items);
        let mut survivors: Vec<_> = saved.items[start..].iter().map(|row| row.id).collect();
        let mut old_count = start;
        let duplicates = deduplicate_items.then(|| {
            let mut duplicates = deduplicate_with(&mut saved.items, |index, kept| {
                if index < start {
                    old_count -= 1;
                } else {
                    survivors[index - start] = kept;
                }
            });
            let incoming = saved.items[old_count..].iter().map(|row| row.id).collect();
            captures::merge(&mut saved.items, &incoming, &mut survivors, &mut duplicates);
            duplicates
        });
        saved.items.rotate_left(old_count);
        saved.save()?;

        let changes = self
            .items
            .iter()
            .zip(survivors)
            .filter_map(|(row, kept)| (row.id != kept).then_some((row.id, kept)))
            .collect();
        self.temporary = false;
        self.items = saved.items;
        if let Some(duplicates) = duplicates {
            self.discard(duplicates);
        }
        Ok(changes)
    }

    /// Only temporary rows are discarded on normal exit. A saved shelf,
    /// its snippets and local originals must survive the session.
    pub fn end_session(&mut self) {
        if self.temporary {
            let items = std::mem::take(&mut self.items);
            self.discard(RemovedItems(items.into_iter().enumerate().collect()));
        }
        self.release_transfers(None);
    }

    pub fn empty(state_path: PathBuf) -> Self {
        Self {
            state_path: Some(state_path),
            ..Self::default()
        }
    }

    pub fn load(state_path: PathBuf) -> io::Result<Self> {
        Self::load_with_deduplication(state_path, true)
    }

    pub fn load_with_deduplication(
        state_path: PathBuf,
        deduplicate_items: bool,
    ) -> io::Result<Self> {
        if !state_path.exists() {
            return Ok(Self::empty(state_path));
        }

        let data = fs::read(&state_path)?;
        let mut items: Vec<ShelfItem> = serde_json::from_slice(&data)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let stored_count = items.len();
        items.retain_mut(|item| {
            if item.managed {
                let Ok(metadata) = item.path.metadata() else {
                    return false;
                };
                if metadata.is_file() {
                    update_note_title(item, metadata.len());
                }
                return true;
            }
            // Shelves saved by 0.7.8 and earlier hold verbatim paths.
            item.path = simplified_path(std::mem::take(&mut item.path));
            item.original = FileIdentity::read(&item.path);
            item.original.is_some()
        });
        let missing_count = stored_count - items.len();
        if missing_count > 0 {
            eprintln!("yeet: removed {missing_count} missing persisted item(s)");
        }
        ensure_unique_ids(&mut items);
        if deduplicate_items {
            deduplicate(&mut items);
        }
        Ok(Self {
            items,
            ..Self::empty(state_path)
        })
    }

    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn items(&self) -> &[ShelfItem] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn add_paths<I>(&mut self, paths: I) -> io::Result<usize>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        Ok(self.add_paths_report(paths)?.added)
    }

    pub fn add_paths_report<I>(&mut self, paths: I) -> io::Result<AddReport>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.add_paths_report_with_deduplication(paths, true)
    }

    pub fn add_paths_report_with_deduplication<I>(
        &mut self,
        paths: I,
        deduplicate_items: bool,
    ) -> io::Result<AddReport>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        let mut known: HashSet<PathBuf> = if deduplicate_items {
            self.items
                .iter()
                .map(|item| comparison_path(&item.path))
                .collect()
        } else {
            HashSet::new()
        };
        let mut report = AddReport::default();

        for path in paths {
            let Some(path) = normalize_existing_path(&path) else {
                report.rejected += 1;
                continue;
            };
            let identity = comparison_path(&path);
            if deduplicate_items && !known.insert(identity.clone()) {
                if let Some(existing) = self
                    .items
                    .iter()
                    .find(|item| comparison_path(&item.path) == identity)
                {
                    report.duplicates.push(existing.path.clone());
                    report.duplicate_ids.push(existing.id);
                } else if !report.duplicates.contains(&path) {
                    // The duplicate may have been inserted earlier in this same batch.
                    report.duplicates.push(path);
                }
                continue;
            }
            let id = Uuid::new_v4();
            self.items.insert(
                0,
                ShelfItem {
                    id,
                    original: FileIdentity::read(&path),
                    path,
                    name: None,
                    pinned: false,
                    managed: false,
                    source_uri: None,
                    mime_type: None,
                },
            );
            report.added += 1;
            report.added_ids.push(id);
        }

        if report.added > 0
            && let Err(error) = self.save()
        {
            self.items.drain(..report.added);
            return Err(error);
        }
        Ok(report)
    }

    pub fn remove(&mut self, index: usize) -> io::Result<Option<ShelfItem>> {
        if index >= self.items.len() {
            return Ok(None);
        }
        let item = self.items[index].clone();
        if item.managed {
            if let Some(transfer) = self.transfers.get_mut(&item.path) {
                transfer.discarded = true;
            } else if let Err(error) = self.delete_managed(&item.path)
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(error);
            }
        }
        self.items.remove(index);
        self.save()?;
        Ok(Some(item))
    }

    /// Detach one user action and persist it in one write. Unlike explicit
    /// deletion, neither a drag acknowledgement nor an undoable removal means
    /// that the snippet file can be unlinked yet.
    pub fn detach(&mut self, matches: impl Fn(&ShelfItem) -> bool) -> io::Result<RemovedItems> {
        let mut removed = Vec::new();
        let mut index = 0;
        self.items.retain(|item| {
            let take = matches(item);
            if take {
                removed.push((index, item.clone()));
            }
            index += 1;
            !take
        });
        if !removed.is_empty()
            && let Err(error) = self.save()
        {
            for (index, item) in removed {
                self.items.insert(index, item);
            }
            return Err(error);
        }
        Ok(RemovedItems(removed))
    }

    /// Apply a batch of external moves and losses in one save. Only user
    /// files follow a move. A clip must never acquire ownership of another
    /// file, since discarding the clip would then unlink that file.
    pub fn update_originals(
        &mut self,
        changes: &HashMap<PathBuf, Option<PathBuf>>,
        deduplicate_items: bool,
    ) -> io::Result<RemovedItems> {
        let previous = std::mem::take(&mut self.items);
        let mut removed = Vec::new();
        // Some monitors report only the source of a rename. A destination
        // row that survives deduplication must point to the incoming file.
        let destinations: HashSet<_> = changes.values().flatten().collect();
        for (index, mut item) in previous.iter().cloned().enumerate() {
            if !item.managed
                && let Some(destination) = changes.get(&item.path)
            {
                let Some(path) = destination else {
                    removed.push((index, item));
                    continue;
                };
                let identity = FileIdentity::read(path);
                if identity.is_none() || (path != &item.path && identity != item.original) {
                    removed.push((index, item));
                    continue;
                }
                item.path.clone_from(path);
                item.original = identity;
            } else if !item.managed && destinations.contains(&item.path) {
                item.original = FileIdentity::read(&item.path);
            }
            self.items.push(item);
        }
        if deduplicate_items {
            deduplicate(&mut self.items);
        }
        if self.items != previous
            && let Err(error) = self.save()
        {
            self.items = previous;
            return Err(error);
        }
        Ok(RemovedItems(removed))
    }

    /// Keep the new row and its ID. A matching path alone must never
    /// confer the pin of a different file that used to live there.
    fn recover_pin(&mut self, removed: &ShelfItem) -> Option<Uuid> {
        if !removed.pinned || removed.managed {
            return None;
        }
        let path = comparison_path(&removed.path);
        let row = self.items.iter_mut().find(|row| {
            !row.managed && row.original == removed.original && comparison_path(&row.path) == path
        })?;
        if row.pinned {
            return None;
        }
        row.pinned = true;
        Some(row.id)
    }

    /// Restore references only. Never move a file back from its destination
    /// or recreate a missing original. Leave missing paths in the same undo
    /// entry so the user can undo a move in Files and try again.
    pub fn restore(
        &mut self,
        removed: &mut RemovedItems,
        deduplicate: bool,
    ) -> io::Result<Vec<Uuid>> {
        let previous = self.items.clone();
        let mut restored = Vec::new();
        let mut pending = Vec::new();
        let mut ids: HashSet<_> = self.items.iter().map(|item| item.id).collect();
        let mut paths: HashSet<_> = self
            .items
            .iter()
            .map(|item| comparison_path(&item.path))
            .collect();
        for (index, item) in &removed.0 {
            if !item.is_available() {
                pending.push((*index, item.clone()));
                continue;
            }
            if !ids.insert(item.id) {
                continue;
            }
            if deduplicate && !paths.insert(comparison_path(&item.path)) {
                restored.extend(self.recover_pin(item));
                continue;
            }
            let position = index.saturating_sub(pending.len()).min(self.items.len());
            self.items.insert(position, item.clone());
            restored.push(item.id);
        }
        let mut duplicates = RemovedItems(Vec::new());
        if deduplicate && removed.items().any(|item| item.managed) {
            let incoming = restored.iter().copied().collect();
            captures::merge(&mut self.items, &incoming, &mut restored, &mut duplicates);
            let mut seen = HashSet::new();
            restored.retain(|id| seen.insert(*id));
        }
        if !restored.is_empty()
            && let Err(error) = self.save()
        {
            self.items = previous;
            return Err(error);
        }
        removed.0 = pending;
        self.discard(duplicates);
        Ok(restored)
    }

    /// The recipient may open the file much later, for example when saving
    /// a draft. Reusing a snippet renews the hold, including for pinned rows.
    pub fn hold_transfers(&mut self, ids: &HashSet<Uuid>) -> Option<Uuid> {
        let mut batch = None;
        for item in &self.items {
            if item.managed && ids.contains(&item.id) {
                self.transfers.insert(
                    item.path.clone(),
                    Transfer {
                        batch: *batch.get_or_insert_with(Uuid::new_v4),
                        discarded: false,
                    },
                );
            }
        }
        batch
    }

    /// Release one batch, or all batches at shutdown. Undo may still own
    /// the file, and a restored or pinned item must never lose its contents.
    pub fn release_transfers(&mut self, batch: Option<Uuid>) {
        let released: Vec<_> = self
            .transfers
            .extract_if(|_, transfer| batch.is_none_or(|id| id == transfer.batch))
            .filter(|(_, transfer)| transfer.discarded)
            .map(|(path, _)| path)
            .collect();
        for path in released {
            self.discard_path(&path);
        }
    }

    pub fn discard(&mut self, removed: RemovedItems) {
        for (_, item) in removed.0 {
            if !item.managed {
                continue;
            }
            if let Some(transfer) = self.transfers.get_mut(&item.path) {
                transfer.discarded = true;
            } else {
                self.discard_path(&item.path);
            }
        }
    }

    fn discard_path(&self, path: &Path) {
        if !self.items.iter().any(|live| live.path == path)
            && let Err(error) = self.delete_managed(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("yeet: could not remove snippet: {error}");
        }
    }

    pub fn remove_after_drop(&mut self, indices: &[usize]) -> io::Result<usize> {
        let mut indices: Vec<usize> = indices.to_vec();
        indices.sort_unstable();
        indices.dedup();

        let mut removed = 0;
        for index in indices.into_iter().rev() {
            if self.items.get(index).is_some_and(|item| !item.pinned) {
                self.remove(index)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub fn remove_paths_after_drop(&mut self, paths: &[PathBuf]) -> io::Result<usize> {
        let paths: HashSet<PathBuf> = paths.iter().map(|path| comparison_path(path)).collect();
        let indices: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                paths
                    .contains(&comparison_path(&item.path))
                    .then_some(index)
            })
            .collect();
        self.remove_after_drop(&indices)
    }

    pub fn remove_ids_after_drop(&mut self, ids: &[Uuid]) -> io::Result<usize> {
        let ids: HashSet<Uuid> = ids.iter().copied().collect();
        let indices: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| ids.contains(&item.id).then_some(index))
            .collect();
        self.remove_after_drop(&indices)
    }

    pub fn clear_unpinned(&mut self) -> io::Result<usize> {
        let indices: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| (!item.pinned).then_some(index))
            .collect();
        self.remove_after_drop(&indices)
    }

    pub fn clear_all(&mut self) -> io::Result<usize> {
        let count = self.items.len();
        while !self.items.is_empty() {
            self.remove(self.items.len() - 1)?;
        }
        Ok(count)
    }

    pub fn add_text(&mut self, text: &str) -> io::Result<bool> {
        Ok(self.add_text_report(text, false)?.added > 0)
    }

    /// Only use the short display name as a fast filter. Two selections
    /// starting with the same line can still have different contents.
    pub fn add_text_report(&mut self, text: &str, deduplicate: bool) -> io::Result<AddReport> {
        let trimmed = text.trim_start();
        if trimmed.is_empty() {
            return Ok(AddReport::default());
        }
        let name = excerpt_line(trimmed, NOTE_TITLE_LIMIT);
        if deduplicate
            && let Some(item) = self.items.iter().find(|item| {
                item.managed
                    && item.mime_type.as_deref() == Some("text/plain")
                    && item.name.as_ref() == Some(&name)
                    && fs::read(&item.path).is_ok_and(|contents| contents == text.as_bytes())
            })
        {
            return Ok(AddReport::duplicate(item));
        }
        self.write_snippet(
            self.named_snippet("note", "txt")?,
            text.as_bytes(),
            name,
            Some("text/plain".into()),
            None,
        )
    }

    pub fn add_png(
        &mut self,
        png: &[u8],
        (width, height): (i32, i32),
        source_uri: Option<String>,
        deduplicate: bool,
    ) -> io::Result<AddReport> {
        // A page can contain many pictures, and the same picture on two
        // pages can have different attribution. Compare the actual PNG too.
        if deduplicate
            && let Some(item) = self.items.iter().find(|item| {
                item.managed
                    && item.mime_type.as_deref() == Some("image/png")
                    && item.source_uri == source_uri
                    && item
                        .path
                        .metadata()
                        .is_ok_and(|m| m.len() == png.len() as u64)
                    && fs::read(&item.path).is_ok_and(|contents| contents == png)
            })
        {
            return Ok(AddReport::duplicate(item));
        }
        // The name in a mail attachment should match the one on the shelf.
        // Keep the private ID in the parent directory, including during undo.
        let path = self.named_snippet(&format!("image-{width}x{height}"), "png")?;
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        self.write_snippet(path, png, name, Some("image/png".into()), source_uri)
    }

    fn named_snippet(&self, stem: &str, extension: &str) -> io::Result<PathBuf> {
        let mut name = format!("{stem}.{extension}");
        let names: HashSet<_> = self
            .items
            .iter()
            .map(|item| &item.path)
            .chain(self.transfers.keys())
            .filter_map(|path| path.file_name())
            .collect();
        let mut number = 1;
        while names.contains(std::ffi::OsStr::new(&name)) {
            number += 1;
            name = format!("{stem}-{number}.{extension}");
        }
        Ok(self.managed_folder()?.join(name))
    }

    fn write_snippet(
        &mut self,
        path: PathBuf,
        contents: &[u8],
        name: String,
        mime_type: Option<String>,
        source_uri: Option<String>,
    ) -> io::Result<AddReport> {
        let result = fs::write(&path, contents)
            .and_then(|()| self.record_snippet(path.clone(), name, mime_type, source_uri));
        if result.is_err() {
            // Only this newly generated path belongs to the failed drop.
            let _ = self.delete_managed(&path);
        }
        result
    }

    pub fn managed_path(&self, extension: &str) -> io::Result<PathBuf> {
        Ok(self.snippets_dir()?.join(format!(
            "snippet-{}.{}",
            Uuid::new_v4(),
            extension.trim_start_matches('.')
        )))
    }

    /// The directory managed snippets are written to, created on demand.
    ///
    /// It lives beside the shelf state so removing an item can delete its
    /// backing file, and falls back to the temporary directory when there is
    /// no persistent state path at all.
    fn snippets_dir(&self) -> io::Result<PathBuf> {
        let base = self
            .state_path
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::temp_dir().join("yeet"));
        let snippets = base.join("snippets");
        fs::create_dir_all(&snippets)?;
        Ok(snippets)
    }

    fn managed_folder(&self) -> io::Result<PathBuf> {
        let folder = self.snippets_dir()?.join(Uuid::new_v4().to_string());
        fs::create_dir(&folder)?;
        Ok(folder)
    }

    /// Stage one drop and publish it in a single shelf write. The add
    /// methods below only prepend rows. On failure the old rows, pins and
    /// transfer lifetimes must survive, including on a temporary shelf.
    fn add_together(
        &mut self,
        add: impl FnOnce(&mut Self) -> io::Result<AddReport>,
    ) -> io::Result<AddReport> {
        let before = self.items.len();
        let temporary = std::mem::replace(&mut self.temporary, true);
        let result = add(self);
        self.temporary = temporary;
        let added = self.items.len() - before;
        if added == 0 {
            return result;
        }
        let result = result.and_then(|report| self.save().map(|()| report));
        if result.is_err() {
            let paths: Vec<_> = self
                .items
                .drain(..added)
                .filter(|item| item.managed)
                .map(|item| item.path)
                .collect();
            for path in paths {
                self.discard_path(&path);
            }
        }
        result
    }

    pub fn add_uri_list(
        &mut self,
        paths: Vec<PathBuf>,
        links: Vec<String>,
        deduplicate: bool,
    ) -> io::Result<AddReport> {
        self.add_together(|shelf| {
            let mut report = shelf.add_paths_report_with_deduplication(paths, deduplicate)?;
            for uri in links {
                report.merge(shelf.add_remote_uri_report_with_deduplication(&uri, deduplicate)?);
            }
            Ok(report)
        })
    }

    pub fn add_managed_copies(&mut self, staged: &[PathBuf]) -> io::Result<AddReport> {
        self.add_together(|shelf| {
            let mut report = AddReport::default();
            for path in staged {
                report.merge(shelf.add_managed_copy(path)?);
            }
            Ok(report)
        })
    }

    /// Take ownership of a file or folder that another application handed over
    /// as bytes. It keeps its name, in a folder of its own, so that a later
    /// drag delivers the same name.
    pub fn add_managed_copy(&mut self, staged: &Path) -> io::Result<AddReport> {
        let Some(name) = staged.file_name() else {
            return Ok(AddReport::default());
        };
        let folder = self.managed_folder()?;
        let path = folder.join(name);
        let name = name.to_string_lossy().into_owned();
        // The temporary directory may be on another volume.
        let result = fs::rename(staged, &path)
            .or_else(|_| copy_tree(staged, &path))
            .and_then(|()| self.record_snippet(path.clone(), name, None, None));
        if result.is_err() {
            let _ = self.delete_managed(&path);
            let _ = fs::remove_dir(folder);
        }
        result
    }

    /// Remove a file Yeet owns, and the folder made to keep its name.
    fn delete_managed(&self, path: &Path) -> io::Result<()> {
        let own_folder = path.parent().filter(|folder| {
            folder.parent() == self.snippets_dir().ok().as_deref()
                && folder
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| Uuid::parse_str(name).is_ok())
        });
        if own_folder.is_some() && path.is_dir() && !path.is_symlink() {
            fs::remove_dir_all(path)?;
        } else {
            fs::remove_file(path)?;
        }
        // Reveal in Files may have let the user save a sibling here.
        // Remove the private directory only if it's still empty.
        if let Some(folder) = own_folder {
            let _ = fs::remove_dir(folder);
        }
        Ok(())
    }

    pub fn add_managed_path(&mut self, path: PathBuf, name: String) -> io::Result<bool> {
        self.add_managed_path_with_mime(path, name, None)
    }

    pub fn add_managed_path_with_mime(
        &mut self,
        path: PathBuf,
        name: String,
        mime_type: Option<String>,
    ) -> io::Result<bool> {
        if !path.exists() {
            return Ok(false);
        }
        self.record_snippet(path, name, mime_type, None)
            .map(|_| true)
    }

    fn record_snippet(
        &mut self,
        path: PathBuf,
        name: String,
        mime_type: Option<String>,
        source_uri: Option<String>,
    ) -> io::Result<AddReport> {
        let id = Uuid::new_v4();
        self.items.insert(
            0,
            ShelfItem {
                id,
                original: None,
                path,
                name: Some(name),
                pinned: false,
                managed: true,
                source_uri,
                mime_type,
            },
        );
        if let Err(error) = self.save() {
            self.items.remove(0);
            return Err(error);
        }
        Ok(AddReport {
            added: 1,
            added_ids: vec![id],
            ..AddReport::default()
        })
    }

    pub fn add_remote_uri(&mut self, uri: &str) -> io::Result<bool> {
        Ok(self.add_remote_uri_report(uri)?.added > 0)
    }

    pub fn add_remote_uri_report(&mut self, uri: &str) -> io::Result<AddReport> {
        self.add_remote_uri_report_with_deduplication(uri, true)
    }

    pub fn add_remote_uri_report_with_deduplication(
        &mut self,
        uri: &str,
        deduplicate_items: bool,
    ) -> io::Result<AddReport> {
        self.add_browser_link(uri, None, deduplicate_items)
    }

    pub fn add_browser_link(
        &mut self,
        uri: &str,
        title: Option<&str>,
        deduplicate_items: bool,
    ) -> io::Result<AddReport> {
        let uri = uri.trim();
        if !is_web_uri(uri) || uri.contains(char::is_control) {
            return Ok(AddReport {
                rejected: 1,
                ..AddReport::default()
            });
        }
        if deduplicate_items
            && let Some(item) = self.items.iter().find(|item| remote_uri_matches(item, uri))
        {
            return Ok(AddReport::duplicate(item));
        }
        // The page's caption is display text only. Keep filenames,
        // deduplication, clipboard text and the shortcut tied to the URL.
        let name = title
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains(char::is_control) && !is_web_uri(s))
            .map_or_else(|| excerpt_line(uri, 80), |s| excerpt_line(s, 80));
        let shortcut = format!("[InternetShortcut]\nURL={uri}\n");
        let stem = glib::Uri::parse(uri, glib::UriFlags::NONE)
            .ok()
            .and_then(|uri| uri.host())
            .filter(|host| {
                (1..=64).contains(&host.len())
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
            })
            .map_or_else(|| "link".to_owned(), |host| format!("link-{host}"));
        self.write_snippet(
            self.named_snippet(&stem, "url")?,
            shortcut.as_bytes(),
            name,
            None,
            Some(uri.to_owned()),
        )
    }

    pub fn toggle_pinned(&mut self, index: usize) -> io::Result<bool> {
        let Some(item) = self.items.get_mut(index) else {
            return Ok(false);
        };
        item.pinned = !item.pinned;
        if let Err(error) = self.save() {
            self.items[index].pinned = !self.items[index].pinned;
            return Err(error);
        }
        Ok(true)
    }

    fn save(&self) -> io::Result<()> {
        if self.temporary {
            return Ok(());
        }
        let Some(path) = &self.state_path else {
            return Ok(());
        };
        let data = serde_json::to_vec_pretty(&self.items).map_err(io::Error::other)?;
        write_atomic(path, &data)
    }
}

fn remote_uri_matches(item: &ShelfItem, uri: &str) -> bool {
    if item.shortcut_uri() == Some(uri) {
        return true;
    }
    if !item.is_shortcut() {
        return false;
    }
    fs::read_to_string(&item.path).is_ok_and(|contents| {
        contents.lines().any(|line| {
            line.strip_prefix("URL=")
                .is_some_and(|stored| stored.trim() == uri)
        })
    })
}

fn normalize_existing_path(path: &Path) -> Option<PathBuf> {
    path.exists().then(|| {
        let resolved = fs::canonicalize(path)
            .map(simplified_path)
            .unwrap_or_else(|_| {
                if path.is_absolute() {
                    path.to_owned()
                } else {
                    std::env::current_dir().unwrap_or_default().join(path)
                }
            });
        keep_as_named(path, resolved)
    })
}

#[cfg(not(windows))]
fn keep_as_named(_named: &Path, resolved: PathBuf) -> PathBuf {
    resolved
}

/// Windows' `canonicalize` also follows junctions and turns `subst` and mapped
/// drives into what they stand for. Dragging such an item off the shelf would
/// then move something other than what was put on it.
#[cfg(windows)]
fn keep_as_named(named: &Path, resolved: PathBuf) -> PathBuf {
    let Ok(named) = std::path::absolute(named).map(simplified_path) else {
        return resolved;
    };
    let drive = |path: &Path| {
        path.components()
            .next()
            .map(|first| first.as_os_str().to_string_lossy().to_lowercase())
    };
    let redirected = drive(&named) != drive(&resolved)
        || named.ancestors().any(|part| {
            part.symlink_metadata()
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
        });
    if redirected { named } else { resolved }
}

/// Copy a file, or a folder with everything in it, to a path not yet taken.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return fs::copy(from, to).map(drop);
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// Windows' `canonicalize` answers in the verbatim `\\?\` form, which the shell
/// and many applications reject. Return the ordinary spelling where it names
/// the same file, and keep the verbatim one for long or unusual paths.
#[cfg(windows)]
pub fn simplified_path(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    let plain = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1..3) == Some(br":\")
    {
        rest.to_owned()
    } else {
        return path;
    };
    // Outside the verbatim form, Windows drops trailing dots and spaces.
    let changes_name = plain
        .split('\\')
        .any(|part| part.ends_with('.') || part.ends_with(' '));
    if changes_name || plain.encode_utf16().count() >= 260 {
        return path;
    }
    PathBuf::from(plain)
}

#[cfg(not(windows))]
pub fn simplified_path(path: PathBuf) -> PathBuf {
    path
}

#[cfg(windows)]
fn comparison_path(path: &Path) -> PathBuf {
    let normalized = normalize_existing_path(path).unwrap_or_else(|| path.to_owned());
    PathBuf::from(normalized.to_string_lossy().to_lowercase())
}

#[cfg(not(windows))]
fn comparison_path(path: &Path) -> PathBuf {
    path.to_owned()
}

/// The first row keeps the position and ID, but any duplicate can carry
/// the pin. Keep paths lossless even when they contain non-UTF-8 bytes.
fn deduplicate(items: &mut Vec<ShelfItem>) -> RemovedItems {
    deduplicate_with(items, |_, _| {})
}

fn deduplicate_with(
    items: &mut Vec<ShelfItem>,
    mut on_duplicate: impl FnMut(usize, Uuid),
) -> RemovedItems {
    #[derive(Eq, Hash, PartialEq)]
    enum Key {
        Link(String),
        Path(PathBuf),
    }
    let mut first = HashMap::<Key, usize>::new();
    let mut removed = Vec::new();
    for (index, item) in std::mem::take(items).into_iter().enumerate() {
        let key = match item.shortcut_uri() {
            Some(uri) => Key::Link(uri.to_owned()),
            None => Key::Path(comparison_path(&item.path)),
        };
        if let Some(&old) = first.get(&key) {
            on_duplicate(index, items[old].id);
            items[old].pinned |= item.pinned;
            removed.push((index, item));
        } else {
            first.insert(key, items.len());
            items.push(item);
        }
    }
    RemovedItems(removed)
}

fn ensure_unique_ids(items: &mut [ShelfItem]) {
    let mut known = HashSet::new();
    for item in items {
        while !known.insert(item.id) {
            item.id = Uuid::new_v4();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_without_restore_does_not_overwrite_saved_pins() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let mut stored = ShelfModel::empty(state.clone());
        stored.add_text("以前の引用").unwrap();
        stored.toggle_pinned(0).unwrap();
        let before = fs::read(&state).unwrap();

        let mut fresh = ShelfModel::temporary(state.clone());
        fresh.add_remote_uri("https://example.org/new").unwrap();
        fresh.toggle_pinned(0).unwrap();
        let new_link = fresh.items()[0].clone();
        assert_eq!(fs::read(&state).unwrap(), before);
        assert_eq!(
            ShelfModel::load(state.clone()).unwrap().items(),
            stored.items()
        );

        let blocker = dir.path().join("shelf.json.tmp");
        fs::create_dir(&blocker).unwrap();
        assert!(fresh.resume_saving(true).is_err());
        assert!(fresh.is_temporary());
        assert_eq!(fresh.items(), std::slice::from_ref(&new_link));
        assert_eq!(fs::read(&state).unwrap(), before);
        fs::remove_dir(blocker).unwrap();
        fresh.resume_saving(true).unwrap();
        fresh.resume_saving(true).unwrap();
        assert!(!fresh.is_temporary());
        assert_eq!(fresh.items(), [new_link, stored.items()[0].clone()]);
        fresh.end_session();
        assert_eq!(ShelfModel::load(state).unwrap().items(), fresh.items());
    }

    #[test]
    fn resuming_keeps_pins_and_only_discards_redundant_shortcuts_after_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let url = "https://example.org/";
        let file = dir.path().join("original");
        fs::write(&file, "original").unwrap();
        let mut saved = ShelfModel::empty(state.clone());
        saved.add_paths([file.clone()]).unwrap();
        saved.toggle_pinned(0).unwrap();
        saved.add_remote_uri(url).unwrap();
        let mut fresh = ShelfModel::temporary(state.clone());
        fresh.add_paths([file.clone()]).unwrap();
        fresh.add_remote_uri(url).unwrap();
        fresh.toggle_pinned(0).unwrap();
        let link = fresh.items()[0].clone();
        let file_id = fresh.items()[1].id;
        let batch = fresh.hold_transfers(&HashSet::from([link.id])).unwrap();
        let selection = fresh.resume_saving_with_ids(true).unwrap();
        assert_eq!(
            selection,
            HashMap::from([
                (link.id, saved.items()[0].id),
                (file_id, saved.items()[1].id)
            ])
        );
        assert_eq!(fresh.items().len(), 2);
        assert!(fresh.items().iter().all(|item| item.pinned));
        assert_eq!(fresh.items()[0].id, saved.items()[0].id);
        assert!(link.path.exists());
        fresh.release_transfers(Some(batch));
        assert!(!link.path.exists());
        assert!(saved.items()[0].path.exists());
        assert_eq!(
            ShelfModel::load(state.clone()).unwrap().items(),
            fresh.items()
        );

        let mut duplicates = ShelfModel::temporary(state.clone());
        duplicates.add_paths([file]).unwrap();
        duplicates.add_remote_uri(url).unwrap();
        assert!(duplicates.resume_saving_with_ids(false).unwrap().is_empty());
        assert_eq!(duplicates.items().len(), 4);
        assert_eq!(
            ShelfModel::load_with_deduplication(state, false)
                .unwrap()
                .items(),
            duplicates.items()
        );
    }

    #[test]
    fn merging_reconciles_old_duplicates_and_remaps_only_temporary_ids() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let path = dir.path().join("report");
        fs::write(&path, "final").unwrap();
        let mut saved = ShelfModel::empty(state.clone());
        saved
            .add_paths_report_with_deduplication([path.clone(), path.clone()], false)
            .unwrap();
        saved.toggle_pinned(1).unwrap();
        saved.add_text("first saved row").unwrap();
        let mut fresh = ShelfModel::temporary(state.clone());
        fresh.add_paths([path]).unwrap();
        fresh.add_text("new").unwrap();
        let selected = fresh.items()[1].id;
        // A colliding identifier must not select the unrelated saved note.
        let collision = saved.items()[0].id;
        fresh.items[0].id = collision;
        let changes = fresh.resume_saving_with_ids(true).unwrap();
        assert_eq!(fresh.items().len(), 3);
        assert_eq!(fresh.items()[1].id, collision);
        assert!(fresh.items()[2].pinned);
        assert_eq!(
            changes,
            HashMap::from([
                (selected, saved.items()[1].id),
                (collision, fresh.items()[0].id),
            ])
        );
        assert_eq!(ShelfModel::load(state).unwrap().items(), fresh.items());
    }

    #[test]
    fn failed_restore_and_temporary_exit_leave_saved_data_and_originals_alone() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        fs::write(&state, "unreadable shelf").unwrap();
        let file = dir.path().join("keep");
        fs::write(&file, "keep").unwrap();
        let mut fresh = ShelfModel::temporary(state.clone());
        fresh.add_paths([file.clone()]).unwrap();
        fresh.add_text("temporary note").unwrap();
        fresh.toggle_pinned(0).unwrap();
        let note = fresh.items()[0].clone();
        fresh.hold_transfers(&HashSet::from([note.id]));
        assert!(fresh.resume_saving(true).is_err());
        assert!(note.path.exists());
        fresh.end_session();
        assert!(!note.path.exists());
        assert_eq!(fs::read_to_string(state).unwrap(), "unreadable shelf");
        assert_eq!(fs::read_to_string(file).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[test]
    fn restoring_two_distinct_non_utf8_paths_does_not_merge_their_pins() {
        use std::os::unix::ffi::OsStrExt;
        let mut model = ShelfModel::in_memory();
        let dir = tempfile::tempdir().unwrap();
        for byte in [0xfd, 0xff] {
            let file = dir.path().join(std::ffi::OsStr::from_bytes(&[byte]));
            fs::write(&file, [byte]).unwrap();
            model.add_paths([file]).unwrap();
        }
        model.toggle_pinned(0).unwrap();
        assert!(deduplicate(&mut model.items).is_empty());
        assert_eq!(model.items().len(), 2);
        assert!(!model.items()[1].pinned);
    }

    #[test]
    fn pictures_from_one_page_and_a_shortcut_survive_reload_independently() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("shelf.json");
        let mut model = ShelfModel::empty(state.clone());
        let url = "https://example.org/results";
        let small = include_bytes!("../assets/icons/yeet-16.png");
        let large = include_bytes!("../assets/icons/yeet-64.png");
        model
            .add_png(small, (16, 16), Some(url.into()), true)
            .unwrap();
        model
            .add_png(large, (64, 64), Some(url.into()), true)
            .unwrap();
        model.toggle_pinned(1).unwrap();
        assert!(model.add_remote_uri(url).unwrap());
        assert!(!model.add_remote_uri(url).unwrap());
        assert_eq!(model.items().len(), 3);
        let reloaded = ShelfModel::load(state).unwrap();
        assert_eq!(reloaded.items(), model.items());
        assert_eq!(fs::read(&reloaded.items()[1].path).unwrap(), large);
        assert_eq!(fs::read(&reloaded.items()[2].path).unwrap(), small);
        assert!(reloaded.items()[2].pinned);
    }

    #[test]
    fn delayed_mail_attachment_outlives_undo_but_not_the_final_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = ShelfModel::empty(dir.path().join("shelf.json"));
        let original = dir.path().join("original");
        fs::write(&original, b"keep").unwrap();
        model.add_paths([original.clone()]).unwrap();
        let file = model.items()[0].id;
        assert!(model.hold_transfers(&HashSet::from([file])).is_none());
        let png = include_bytes!("../assets/icons/yeet-16.png");
        model.add_png(png, (16, 16), None, true).unwrap();
        let image = model.items()[0].clone();
        let ids = HashSet::from([file, image.id]);
        let first = model.hold_transfers(&ids).unwrap();
        let mut removed = model.detach(|_| true).unwrap();
        model.restore(&mut removed, true).unwrap();
        let second = model.hold_transfers(&ids).unwrap();
        let removed = model.detach(|_| true).unwrap();
        model.discard(removed);
        assert!(model.is_empty());
        model.release_transfers(Some(first));
        assert_eq!(fs::read(&image.path).unwrap(), png);

        // A second photo with the same dimensions needs a different name
        // even while the first is attached to a draft and off the shelf.
        model.add_png(png, (16, 16), None, true).unwrap();
        assert_eq!(model.items()[0].display_name(), "image-16x16-2.png");
        model.release_transfers(Some(second));
        assert!(!image.path.parent().unwrap().exists());
        assert_eq!(fs::read(&model.items()[0].path).unwrap(), png);
        assert_eq!(fs::read(original).unwrap(), b"keep");
    }

    #[test]
    fn transfer_cleanup_respects_pins_undo_and_explicit_removals() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = ShelfModel::empty(dir.path().join("shelf.json"));
        model.add_text("pinned").unwrap();
        model.toggle_pinned(0).unwrap();
        model.add_text("sent").unwrap();
        let rows = model.items().to_vec();
        let ids = rows.iter().map(|item| item.id).collect();
        let batch = model.hold_transfers(&ids).unwrap();
        let mut pending = model.detach(|i| !i.pinned).unwrap();
        model.release_transfers(Some(batch));
        assert_eq!(model.restore(&mut pending, true).unwrap(), [rows[0].id]);
        assert_eq!(model.items(), rows);

        model.hold_transfers(&ids).unwrap();
        model.add_text("unsent").unwrap();
        let unsent = model.items()[0].path.clone();
        let expired = model.detach(|i| !i.pinned).unwrap();
        model.discard(expired);
        assert!(!unsent.exists());
        assert_eq!(fs::read(&rows[0].path).unwrap(), b"sent");
        model.release_transfers(None);
        assert!(!rows[0].path.exists());
        assert_eq!(fs::read(&rows[1].path).unwrap(), b"pinned");
        assert!(model.transfers.is_empty());
    }

    #[test]
    fn attachments_have_readable_names_and_cleanup_leaves_other_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = ShelfModel::empty(dir.path().join("shelf.json"));
        model.add_text("one").unwrap();
        model.add_text("two").unwrap();
        model
            .add_remote_uri("https://example.org:8080/photo?x=1")
            .unwrap();
        model.add_remote_uri("https://example.org/another").unwrap();
        model.add_remote_uri("https://[::1]/doc").unwrap();
        assert!(
            !model
                .add_remote_uri("https://example.org/\0hidden")
                .unwrap()
        );
        let names: Vec<_> = model
            .items()
            .iter()
            .map(|i| i.path.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "link.url",
                "link-example.org-2.url",
                "link-example.org.url",
                "note-2.txt",
                "note.txt"
            ]
        );
        let sibling = model.items()[0].path.with_file_name("user file.txt");
        fs::write(&sibling, b"keep").unwrap();
        model.clear_all().unwrap();
        assert_eq!(fs::read(sibling).unwrap(), b"keep");
    }

    #[test]
    fn failed_multi_drop_preserves_existing_notes_and_discards_only_new_copies() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("shelf.json");
        let mut shelf = ShelfModel::empty(state.clone());
        shelf.add_text("keep").unwrap();
        let note = shelf.items()[0].clone();
        let before = fs::read(&state).unwrap();
        let snippets = temp.path().join("snippets");
        let original = temp.path().join("original.txt");
        fs::write(&original, "original").unwrap();
        let blocker = temp.path().join("shelf.json.tmp");
        fs::create_dir(&blocker).unwrap();
        let links = vec![
            "https://example.org/1".into(),
            "https://example.org/2".into(),
        ];
        assert!(
            shelf
                .add_uri_list(vec![original.clone()], links, true)
                .is_err()
        );
        assert_eq!(shelf.items(), std::slice::from_ref(&note));
        assert_eq!(fs::read(&state).unwrap(), before);
        assert_eq!(fs::read_dir(&snippets).unwrap().count(), 1);
        fs::remove_dir(blocker).unwrap();
        let staged = [temp.path().join("draft"), temp.path().join("missing")];
        fs::write(&staged[0], "copy").unwrap();
        assert!(shelf.add_managed_copies(&staged).is_err());
        assert_eq!(shelf.items(), std::slice::from_ref(&note));
        assert_eq!(fs::read(&state).unwrap(), before);
        assert_eq!(fs::read_dir(&snippets).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(&note.path).unwrap(), "keep");
        assert_eq!(fs::read_to_string(original).unwrap(), "original");
        for path in &staged {
            fs::write(path, "new copy").unwrap();
        }
        assert_eq!(shelf.add_managed_copies(&staged).unwrap().added, 2);
        assert_eq!(shelf.items(), ShelfModel::load(state).unwrap().items());
    }

    #[test]
    fn temporary_multi_drop_stays_temporary() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("shelf.json");
        let mut shelf = ShelfModel::temporary(state.clone());
        let link = String::from("https://example.org/");
        let added = shelf
            .add_uri_list(vec![], vec![link.clone(), link], true)
            .unwrap();
        assert_eq!(added.added, 1);
        assert_eq!(added.duplicate_ids, added.added_ids);
        assert!(shelf.is_temporary());
        assert!(!state.exists());
    }

    #[test]
    fn failed_snippet_save_leaves_no_file_or_row_and_can_be_retried() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("shelf.json");
        let png = include_bytes!("../assets/icons/yeet-16.png");
        let mut model = ShelfModel::empty(state.clone());
        model.add_text("keep this one").unwrap();
        let first = model.items()[0].clone();
        let blocker = temp.path().join("shelf.json.tmp");
        fs::create_dir(&blocker).unwrap();
        assert!(model.add_png(png, (16, 16), None, true).is_err());
        assert!(model.add_remote_uri("https://example.org/").is_err());
        assert!(model.add_text("another").is_err());
        assert_eq!(model.items(), std::slice::from_ref(&first));
        assert_eq!(
            fs::read_dir(temp.path().join("snippets")).unwrap().count(),
            1
        );
        assert_eq!(fs::read_to_string(first.path).unwrap(), "keep this one");
        fs::remove_dir(blocker).unwrap();
        let report = model.add_png(png, (16, 16), None, true).unwrap();
        assert_eq!(report.added_ids, [model.items()[0].id]);
        assert_eq!(model.items(), ShelfModel::load(state).unwrap().items());
    }

    #[test]
    fn moved_and_missing_originals_keep_their_positions_pins_and_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = simplified_path(tmp.path().canonicalize().unwrap());
        let state = dir.join("shelf.json");
        let mut model = ShelfModel::empty(state.clone());
        let a = dir.join("a");
        let b = dir.join("b");
        let new = dir.join("名前変更 🍵");
        fs::write(&a, "one").unwrap();
        fs::write(&b, "two").unwrap();
        model.add_paths([a.clone(), b.clone()]).unwrap();
        model.toggle_pinned(0).unwrap();
        model.toggle_pinned(1).unwrap();
        model.add_text("keep the clip").unwrap();
        let mut expected = model.items.clone();
        fs::rename(&a, &new).unwrap();
        let trashed = dir.join("trash");
        fs::rename(&b, &trashed).unwrap();
        let changes = HashMap::from([
            (a, Some(new.clone())),
            (b.clone(), None),
            (expected[0].path.clone(), None),
        ]);
        let mut removed = model.update_originals(&changes, true).unwrap();
        expected[2].path = new;
        assert_eq!(
            model.items(),
            [&expected[0], &expected[2]].map(Clone::clone)
        );
        assert_eq!(
            ShelfModel::load(state.clone()).unwrap().items(),
            model.items()
        );
        assert!(model.restore(&mut removed, true).unwrap().is_empty());
        fs::write(&b, "a different file at the same path").unwrap();
        assert!(model.restore(&mut removed, true).unwrap().is_empty());
        assert!(!removed.is_empty());
        fs::remove_file(&b).unwrap();
        fs::rename(trashed, &b).unwrap();
        assert_eq!(model.restore(&mut removed, true).unwrap(), [expected[1].id]);
        assert_eq!(ShelfModel::load(state).unwrap().items(), expected);
    }

    #[test]
    fn moving_onto_a_listed_path_respects_deduplication_and_keeps_the_pin() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = simplified_path(tmp.path().canonicalize().unwrap());
        let source = dir.join("source");
        let target = dir.join("target");
        for dedup in [true, false] {
            fs::write(&source, "new").unwrap();
            fs::write(&target, "old").unwrap();
            let mut model = ShelfModel::in_memory();
            model.add_paths([source.clone(), target.clone()]).unwrap();
            model.toggle_pinned(1).unwrap();
            fs::rename(&source, &target).unwrap();
            let changes = HashMap::from([(source.clone(), Some(target.clone()))]);
            assert!(model.update_originals(&changes, dedup).unwrap().is_empty());
            assert_eq!(model.items.len(), if dedup { 1 } else { 2 });
            assert!(model.items.last().unwrap().pinned);
            assert!(model.items.iter().all(|i| i.path == target));
            assert!(model.items.iter().all(ShelfItem::is_available));
        }
    }

    #[test]
    fn reusing_the_path_does_not_make_a_different_file_available() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("agenda.txt");
        fs::write(&path, "original").unwrap();
        let mut model = ShelfModel::in_memory();
        model.add_paths([path.clone()]).unwrap();
        let item = &model.items()[0];
        assert!(item.is_available());
        #[cfg(windows)]
        assert!(item.original.unwrap().file_id.is_some());
        let moved = tmp.path().join("final.txt");
        fs::rename(&path, &moved).unwrap();
        fs::write(&path, "different").unwrap();
        assert!(!item.is_available());
        fs::remove_file(&path).unwrap();
        fs::rename(moved, path).unwrap();
        assert!(item.is_available());
    }

    #[test]
    fn failed_save_rolls_back_both_moved_and_missing_entries() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, "one").unwrap();
        fs::write(&b, "two").unwrap();
        let mut model = ShelfModel::in_memory();
        model.add_paths([a.clone(), b]).unwrap();
        let before = model.items.clone();
        model.state_path = Some(a.join("not-a-directory"));
        let changes = HashMap::from([
            (before[0].path.clone(), Some(dir.path().join("new"))),
            (before[1].path.clone(), None),
        ]);
        assert!(model.update_originals(&changes, true).is_err());
        assert_eq!(model.items, before);
    }

    #[test]
    fn a_single_managed_item_reports_whether_it_was_added() {
        assert_eq!(AddReport::for_added(true).added, 1);
        assert_eq!(AddReport::for_added(false).added, 0);
        assert!(AddReport::for_added(false).added_ids.is_empty());
    }

    #[test]
    fn add_rejects_missing_and_duplicate_paths() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("one.txt");
        fs::write(&file, "one").unwrap();
        let mut model = ShelfModel::in_memory();

        let added = model
            .add_paths([file.clone(), file.clone(), directory.path().join("missing")])
            .unwrap();

        assert_eq!(added, 1);
        assert_eq!(model.items().len(), 1);
    }

    #[test]
    fn add_report_identifies_duplicate_files_and_accepts_directories() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("one.txt");
        let folder = directory.path().join("folder");
        fs::write(&file, "one").unwrap();
        fs::create_dir(&folder).unwrap();
        let mut model = ShelfModel::in_memory();

        let report = model
            .add_paths_report([
                file.clone(),
                folder.clone(),
                file,
                directory.path().join("missing"),
            ])
            .unwrap();

        assert_eq!(report.added, 2);
        assert_eq!(report.duplicates.len(), 1);
        assert_eq!(report.rejected, 1);
        assert!(model.items().iter().any(|item| item.path.is_dir()));
    }

    #[test]
    fn remote_urls_are_managed_and_report_the_existing_item_on_duplicate() {
        let directory = tempfile::tempdir().unwrap();
        let mut model = ShelfModel::empty(directory.path().join("state.json"));

        let first = model
            .add_remote_uri_report("https://example.com/download?id=1")
            .unwrap();
        assert_eq!(first.added, 1);
        let path = model.items()[0].path.clone();
        assert_eq!(
            model.items()[0].source_uri.as_deref(),
            Some("https://example.com/download?id=1")
        );

        let duplicate = model
            .add_remote_uri_report("https://example.com/download?id=1")
            .unwrap();
        assert_eq!(duplicate.added, 0);
        assert_eq!(duplicate.duplicates, vec![path]);
        assert_eq!(model.items().len(), 1);

        let unsupported = model
            .add_remote_uri_report("ftp://example.com/file")
            .unwrap();
        assert_eq!(unsupported.rejected, 1);
    }

    #[test]
    fn pinned_items_survive_drop_and_clear() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::write(&first, "first").unwrap();
        fs::write(&second, "second").unwrap();
        let mut model = ShelfModel::in_memory();
        model.add_paths([first, second]).unwrap();
        model.toggle_pinned(0).unwrap();

        assert_eq!(model.remove_after_drop(&[0, 1]).unwrap(), 1);
        assert_eq!(model.clear_unpinned().unwrap(), 0);
        assert_eq!(model.items().len(), 1);
        assert!(model.items()[0].pinned);
    }

    #[test]
    fn state_is_restored_and_missing_entries_are_removed() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state.json");
        let file = directory.path().join("kept.txt");
        fs::write(&file, "kept").unwrap();
        let mut model = ShelfModel::load(state.clone()).unwrap();
        model.add_paths([file.clone()]).unwrap();

        let restored = ShelfModel::load(state.clone()).unwrap();
        assert_eq!(restored.items().len(), 1);

        fs::remove_file(file).unwrap();
        let restored = ShelfModel::load(state).unwrap();
        assert!(restored.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_paths_are_shown_in_the_form_the_shell_accepts() {
        let plain = |path: &str| simplified_path(PathBuf::from(path));
        assert_eq!(
            plain(r"\\?\C:\Users\a b\x.txt"),
            Path::new(r"C:\Users\a b\x.txt")
        );
        assert_eq!(
            plain(r"\\?\UNC\server\share\x.txt"),
            Path::new(r"\\server\share\x.txt")
        );
        for kept in [
            r"\\?\Volume{0f3c}\x.txt",
            r"\\?\C:\ends with dot.\x",
            r"\\?\C:\trailing space \x",
        ] {
            assert_eq!(plain(kept), Path::new(kept));
        }
        let long = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(plain(&long), Path::new(&long));
    }

    #[cfg(windows)]
    #[test]
    fn added_and_reloaded_files_never_keep_the_verbatim_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.txt");
        fs::write(&file, "x").unwrap();
        let state = dir.path().join("shelf.json");
        let mut model = ShelfModel::empty(state.clone());
        model.add_paths([file.canonicalize().unwrap()]).unwrap();
        assert!(!model.items()[0].path.to_str().unwrap().starts_with(r"\\?\"));

        // A shelf written by an older version.
        let old = fs::read_to_string(&state).unwrap();
        let verbatim = serde_json::to_string(&file.canonicalize().unwrap()).unwrap();
        let current = serde_json::to_string(&model.items()[0].path).unwrap();
        fs::write(&state, old.replace(&current, &verbatim)).unwrap();
        let loaded = ShelfModel::load(state).unwrap();
        assert_eq!(loaded.items()[0].path, model.items()[0].path);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_shelved_as_itself_not_as_its_target() {
        let temporary = tempfile::tempdir().unwrap();
        let root = simplified_path(temporary.path().canonicalize().unwrap());
        let target = root.join("real");
        let link = root.join("link");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("inside.txt"), "x").unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &target])
            .output()
            .unwrap();
        assert!(made.status.success());

        let mut shelf = ShelfModel::empty(root.join("shelf.json"));
        shelf
            .add_paths([link.clone(), link.join("inside.txt")])
            .unwrap();
        let mut stored: Vec<_> = shelf.items().iter().map(|item| item.path.clone()).collect();
        stored.sort();
        assert_eq!(stored, [link.clone(), link.join("inside.txt")]);
        // The junction and the folder behind it are two different things.
        assert_eq!(shelf.add_paths([target.clone()]).unwrap(), 1);
        fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn a_received_copy_keeps_its_name_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = ShelfModel::empty(dir.path().join("shelf.json"));
        let staged = dir.path().join("見積書.pdf");
        fs::write(&staged, "pdf").unwrap();
        let folder = dir.path().join("photos");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("one.png"), "png").unwrap();

        assert_eq!(model.add_managed_copy(&staged).unwrap().added, 1);
        assert_eq!(model.add_managed_copy(&folder).unwrap().added, 1);
        let mut kept: Vec<_> = model.items().iter().map(|item| item.path.clone()).collect();
        // Files before folders, whatever order the shelf lists them in.
        kept.sort_by_key(|path| path.is_dir());
        assert_eq!(kept[0].file_name().unwrap(), "見積書.pdf");
        assert_eq!(fs::read(kept[1].join("one.png")).unwrap(), b"png");

        model.clear_all().unwrap();
        for path in kept {
            assert!(!path.parent().unwrap().exists());
        }
        assert!(dir.path().join("snippets").exists());
    }

    #[test]
    fn paths_are_stable_drag_identities() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::write(&first, "first").unwrap();
        fs::write(&second, "second").unwrap();
        let mut model = ShelfModel::in_memory();
        model.add_paths([first.clone(), second.clone()]).unwrap();
        model.toggle_pinned(0).unwrap();

        assert_eq!(model.remove_paths_after_drop(&[first, second]).unwrap(), 1);
        assert_eq!(model.items().len(), 1);
        assert!(model.items()[0].pinned);
    }

    #[test]
    fn ids_are_stable_drag_identities_and_keep_pinned_items() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::write(&first, "first").unwrap();
        fs::write(&second, "second").unwrap();
        let mut model = ShelfModel::in_memory();
        model.add_paths([first, second]).unwrap();
        model.toggle_pinned(0).unwrap();
        let ids: Vec<Uuid> = model.items().iter().map(|item| item.id).collect();

        assert_eq!(model.remove_ids_after_drop(&ids).unwrap(), 1);
        assert_eq!(model.items().len(), 1);
        assert!(model.items()[0].pinned);
    }

    #[test]
    fn repeated_paths_are_kept_when_deduplication_is_disabled() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("repeat.txt");
        fs::write(&file, "repeat").unwrap();
        let mut model = ShelfModel::in_memory();

        let first = model
            .add_paths_report_with_deduplication([file.clone()], false)
            .unwrap();
        let second = model
            .add_paths_report_with_deduplication([file], false)
            .unwrap();

        assert_eq!(first.added, 1);
        assert_eq!(second.added, 1);
        assert!(second.duplicates.is_empty());
        assert!(second.duplicate_ids.is_empty());
        assert_eq!(model.items().len(), 2);
        assert_ne!(model.items()[0].id, model.items()[1].id);
    }

    #[test]
    fn item_ids_survive_a_reload() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state.json");
        let file = directory.path().join("kept.txt");
        fs::write(&file, "kept").unwrap();
        let mut model = ShelfModel::load(state.clone()).unwrap();
        model.add_paths([file]).unwrap();
        let id = model.items()[0].id;

        let restored = ShelfModel::load(state).unwrap();

        assert_eq!(restored.items().len(), 1);
        assert_eq!(restored.items()[0].id, id);
    }

    #[test]
    fn persisted_items_sharing_an_id_are_given_unique_ids() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state.json");
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::write(&first, "first").unwrap();
        fs::write(&second, "second").unwrap();
        let shared = Uuid::new_v4();
        let stored = serde_json::json!([
            {"id": shared, "path": first},
            {"id": shared, "path": second},
        ]);
        fs::write(&state, serde_json::to_vec(&stored).unwrap()).unwrap();

        let model = ShelfModel::load(state).unwrap();

        assert_eq!(model.items().len(), 2);
        assert_ne!(model.items()[0].id, model.items()[1].id);
    }

    #[test]
    fn ellipses_identify_clipped_notes_and_links_without_changing_the_contents() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("shelf.json");
        let mut model = ShelfModel::empty(state.clone());
        let exact = "茶🍵".repeat(32);
        let longer = format!("{exact}会");
        let lines = "  講座のご案内  \r\n\n明日も開催します。";
        for (note, title) in [
            (format!("\n{exact}\n "), exact.clone()),
            (longer.clone(), format!("{exact}…")),
            (lines.into(), "講座のご案内…".into()),
        ] {
            model.add_text(&note).unwrap();
            let item = &model.items()[0];
            assert_eq!(item.display_name(), title);
            assert_eq!(fs::read_to_string(&item.path).unwrap(), note);
        }
        // Simulate a shelf saved before the truncation marker was added.
        model.items[1].name = Some(exact.clone());
        model.items[0].name = Some("講座のご案内".into());
        model.save().unwrap();
        let mut model = ShelfModel::load(state).unwrap();
        assert_eq!(model.items()[2].display_name(), exact);
        assert_eq!(model.items()[1].display_name(), format!("{exact}…"));
        assert_eq!(model.items()[0].display_name(), "講座のご案内…");
        for note in [&longer[..], lines] {
            assert_eq!(model.add_text_report(note, true).unwrap().added, 0);
        }
        let link = format!("https://example.org/{}", "a".repeat(60));
        let full = format!("{link}?revision=3");
        model.add_remote_uri(&full).unwrap();
        assert_eq!(model.items()[0].display_name(), format!("{link}…"));
        assert_eq!(model.items()[0].shortcut_uri(), Some(full.as_str()));
    }

    #[test]
    fn text_deduplication_compares_the_entire_selection_and_respects_settings() {
        let directory = tempfile::tempdir().unwrap();
        let mut model = ShelfModel::empty(directory.path().join("shelf.json"));
        let text = "  日程\n  café 🍵\n";
        let first = model.add_text_report(text, true).unwrap();
        let duplicate = model.add_text_report(text, true).unwrap();
        assert_eq!(duplicate.duplicate_ids, first.added_ids);
        assert_eq!(
            model.add_text_report("日程\n他の段落", true).unwrap().added,
            1
        );
        assert_eq!(model.add_text_report(text, false).unwrap().added, 1);
        assert_eq!(model.add_text_report("  \n", true).unwrap().added, 0);
        assert_eq!(model.items().len(), 3);
        assert_eq!(fs::read_to_string(&model.items()[0].path).unwrap(), text);
    }

    #[test]
    fn removed_items_are_readable_until_expiry_and_undo_restores_order_and_ids() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("shelf.json");
        let original = directory.path().join("original");
        fs::write(&original, "keep").unwrap();
        let mut model = ShelfModel::empty(state.clone());
        model.add_text("handoff").unwrap();
        model.add_text("pinned").unwrap();
        model.toggle_pinned(0).unwrap();
        model.add_paths([original.clone()]).unwrap();
        let before = model.items().to_vec();
        let mut removed = model.detach(|item| !item.pinned).unwrap();
        assert_eq!(
            ShelfModel::load(state.clone()).unwrap().items(),
            &before[1..2]
        );
        assert_eq!(fs::read_to_string(&before[2].path).unwrap(), "handoff");
        assert_eq!(
            model.restore(&mut removed, true).unwrap(),
            [before[0].id, before[2].id]
        );
        assert_eq!(ShelfModel::load(state).unwrap().items(), before);
        model.discard(removed);
        assert!(before[2].path.exists());
        let removed = model.detach(|item| !item.pinned).unwrap();
        model.discard(removed);
        assert!(!before[2].path.exists());
        assert!(before[1].path.exists());
        assert_eq!(fs::read_to_string(original).unwrap(), "keep");
    }

    #[test]
    fn undo_does_not_recreate_moved_files_or_duplicate_live_references() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original");
        let moved = directory.path().join("moved");
        fs::write(&path, "keep").unwrap();
        let mut model = ShelfModel::in_memory();
        model.add_paths([path.clone()]).unwrap();
        let mut removed = model.detach(|_| true).unwrap();
        fs::rename(&path, &moved).unwrap();
        assert!(model.restore(&mut removed, true).unwrap().is_empty());
        assert!(!removed.is_empty());
        assert!(!path.exists());
        fs::rename(moved, &path).unwrap();
        model.add_paths([path.clone()]).unwrap();
        assert!(model.restore(&mut removed, true).unwrap().is_empty());
        assert!(removed.is_empty());
        let mut removed = model.detach(|_| true).unwrap();
        model.add_paths([path]).unwrap();
        assert_eq!(model.restore(&mut removed, false).unwrap().len(), 1);
        assert_eq!(model.items().len(), 2);
    }

    #[test]
    fn undo_restores_a_readded_originals_pin_without_replacing_the_new_row() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let path = dir.path().join("講座 v3.webp");
        let other = dir.path().join("other");
        fs::write(&path, "original").unwrap();
        fs::write(&other, "other").unwrap();
        let mut model = ShelfModel::empty(state.clone());
        model.add_paths([other, path.clone()]).unwrap();
        model.toggle_pinned(0).unwrap();
        let mut removed = model.detach(|_| true).unwrap();
        model.add_paths([path.clone()]).unwrap();
        let new_row = model.items()[0].clone();

        // The pin change and the other restored row are one transaction.
        let blocker = dir.path().join("shelf.json.tmp");
        fs::create_dir(&blocker).unwrap();
        assert!(model.restore(&mut removed, true).is_err());
        assert_eq!(model.items(), std::slice::from_ref(&new_row));
        assert_eq!(removed.items().len(), 2);
        fs::remove_dir(blocker).unwrap();
        let restored = model.restore(&mut removed, true).unwrap();
        assert!(removed.is_empty());
        assert_eq!(model.items().len(), 2);
        assert_eq!(restored, [new_row.id, model.items()[1].id]);
        assert!(model.items()[0].pinned);
        assert_eq!(model.items()[0].id, new_row.id);
        assert_eq!(ShelfModel::load(state).unwrap().items(), model.items());
        assert_eq!(fs::read_to_string(path).unwrap(), "original");
    }

    #[test]
    fn only_the_returned_original_can_recover_a_pin_after_readding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original");
        let away = dir.path().join("away");
        fs::write(&path, "keep").unwrap();
        let mut model = ShelfModel::in_memory();
        model.add_paths([path.clone()]).unwrap();
        model.toggle_pinned(0).unwrap();
        let mut removed = model.detach(|_| true).unwrap();
        let paths = HashSet::from([path.as_path()]);
        model.add_paths([path.clone()]).unwrap();
        removed.forget_readded(&paths);
        assert!(!removed.is_empty());
        assert_eq!(
            model.restore(&mut removed, true).unwrap(),
            [model.items()[0].id]
        );
        assert!(model.items()[0].pinned);

        let mut removed = model.detach(|_| true).unwrap();
        fs::rename(&path, away).unwrap();
        fs::write(&path, "different").unwrap();
        model.add_paths([path.clone()]).unwrap();
        assert!(model.restore(&mut removed, true).unwrap().is_empty());
        assert!(!model.items()[0].pinned);
        removed.forget_readded(&paths);
        assert!(removed.is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), "different");
    }

    #[test]
    fn partial_undo_can_retry_only_the_missing_originals_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let files = ["four", "three", "two", "one"].map(|p| dir.path().join(p));
        for file in &files {
            fs::write(file, "keep").unwrap();
        }
        let mut model = ShelfModel::empty(dir.path().join("shelf.json"));
        model.add_paths(files).unwrap();
        model.toggle_pinned(2).unwrap();
        let before = model.items().to_vec();
        let mut removed = model.detach(|item| !item.pinned).unwrap();
        let moved = dir.path().join("moved");
        fs::rename(&before[0].path, &moved).unwrap();
        assert_eq!(
            model.restore(&mut removed, true).unwrap(),
            [before[1].id, before[3].id]
        );
        assert_eq!(model.items(), &before[1..]);
        assert!(!removed.is_empty());
        fs::rename(moved, &before[0].path).unwrap();
        assert_eq!(model.restore(&mut removed, true).unwrap(), [before[0].id]);
        assert!(removed.is_empty());
        assert_eq!(model.items(), before);
    }

    #[test]
    fn undoable_edits_roll_back_when_the_shelf_cannot_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = ShelfModel::empty(dir.path().join("shelf.json"));
        model.add_text("one").unwrap();
        model.add_text("two").unwrap();
        let before = model.items().to_vec();
        model.state_path = Some(dir.path().to_path_buf());
        assert!(model.toggle_pinned(0).is_err());
        assert!(model.add_paths([dir.path().to_owned()]).is_err());
        assert!(model.detach(|_| true).is_err());
        assert_eq!(model.items(), before);
        model.state_path = None;
        let mut removed = model.detach(|_| true).unwrap();
        model.state_path = Some(dir.path().to_owned());
        assert!(model.restore(&mut removed, true).is_err());
        assert!(!removed.is_empty());
        assert!(model.is_empty());
        assert!(before.iter().all(|item| item.path.exists()));
    }

    #[test]
    fn managed_text_is_deleted_with_its_item() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state.json");
        let mut model = ShelfModel::load(state).unwrap();
        assert!(model.add_text("hello").unwrap());
        let snippet = model.items()[0].path.clone();
        assert!(snippet.exists());
        assert_eq!(model.items()[0].mime_type.as_deref(), Some("text/plain"));

        model.remove(0).unwrap();
        assert!(!snippet.exists());
    }

    #[test]
    fn managed_image_mime_is_persisted_and_file_is_collected() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state.json");
        let mut model = ShelfModel::load(state.clone()).unwrap();
        let image = model.managed_path("png").unwrap();
        fs::write(&image, b"png bytes").unwrap();

        assert!(
            model
                .add_managed_path_with_mime(
                    image.clone(),
                    "Image snippet".to_owned(),
                    Some("image/png".to_owned()),
                )
                .unwrap()
        );
        assert_eq!(model.items()[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(
            ShelfModel::load(state).unwrap().items()[0]
                .mime_type
                .as_deref(),
            Some("image/png")
        );

        model.remove(0).unwrap();
        assert!(!image.exists());
    }

    #[test]
    fn managed_gc_failure_keeps_the_item_for_a_retry() {
        let directory = tempfile::tempdir().unwrap();
        let managed_directory = directory.path().join("not-a-file");
        fs::create_dir(&managed_directory).unwrap();
        let mut model = ShelfModel::in_memory();
        assert!(
            model
                .add_managed_path(managed_directory.clone(), "Managed directory".to_owned())
                .unwrap()
        );

        assert!(model.remove(0).is_err());
        assert_eq!(model.items().len(), 1);
        assert!(managed_directory.exists());
    }
}
