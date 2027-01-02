//! Reconcile managed copies when restoring a temporary shelf or undoing
//! a removal. Ordinary startup and file watcher updates need no content reads.

use super::{RemovedItems, ShelfItem};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use uuid::Uuid;

#[derive(Eq, Hash, PartialEq)]
enum Capture {
    Link(String),
    Content {
        kind: String,
        source: Option<String>,
        size: u64,
    },
}

impl Capture {
    fn key(item: &ShelfItem) -> Option<Self> {
        if let Some(uri) = item.shortcut_uri() {
            return Some(Self::Link(uri.to_owned()));
        }
        let kind @ ("text/plain" | "image/png") = item.mime_type.as_deref()? else {
            return None;
        };
        let metadata = item.path.metadata().ok()?;
        metadata.is_file().then(|| Self::Content {
            kind: kind.to_owned(),
            source: item.source_uri.clone(),
            size: metadata.len(),
        })
    }
}

/// A capture saved twice has two backing paths. Keep the row already on
/// the shelf even when Undo places an incoming row ahead of it. Leave
/// preexisting pairs alone, as the user might have kept both on purpose.
pub(super) fn merge(
    items: &mut Vec<ShelfItem>,
    incoming_ids: &HashSet<Uuid>,
    survivors: &mut [Uuid],
    discarded: &mut RemovedItems,
) {
    if incoming_ids.is_empty() {
        return;
    }
    let (new, existing): (Vec<_>, Vec<_>) = (0..items.len())
        .filter(|&i| items[i].managed)
        .partition(|&i| incoming_ids.contains(&items[i].id));
    if new.is_empty() {
        return;
    }
    let mut candidates = HashMap::<Capture, Vec<usize>>::new();
    let mut replaced = HashMap::new();
    for i in existing.into_iter().chain(new) {
        let item = &items[i];
        let Some(key) = Capture::key(item) else {
            continue;
        };
        let group = candidates.entry(key).or_default();
        // A URL identifies a shortcut. The same page can supply many
        // pictures. If either file cannot be read, preserve both rows.
        if incoming_ids.contains(&item.id)
            && let Some(&old) = group.iter().find(|&&old| {
                item.shortcut_uri().is_some()
                    || same_contents(&items[old].path, &item.path).unwrap_or(false)
            })
        {
            replaced.insert(item.id, items[old].id);
            items[old].pinned |= item.pinned;
        } else {
            group.push(i);
        }
    }
    if replaced.is_empty() {
        return;
    }
    // Follow the surviving ID. The caller defers cleanup until the shelf
    // is safely written and any open transfers have finished.
    for id in survivors {
        if let Some(&kept) = replaced.get(id) {
            *id = kept;
        }
    }
    let mut index = 0;
    items.retain(|item| {
        let duplicate = replaced.contains_key(&item.id);
        if duplicate {
            discarded.0.push((index, item.clone()));
        }
        index += 1;
        !duplicate
    });
}

fn same_contents(left: &Path, right: &Path) -> io::Result<bool> {
    let mut left = fs::File::open(left)?;
    let mut right = fs::File::open(right)?;
    let mut a = [0; 16384];
    let mut b = [0; 16384];
    loop {
        let n = left.read(&mut a)?;
        if n == 0 {
            return Ok(right.read(&mut b[..1])? == 0);
        }
        right.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ShelfModel;

    #[test]
    fn resuming_merges_exact_captures_only_after_the_save_commits() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let url = Some("https://example.org/workshop".to_string());
        let mut saved = ShelfModel::empty(state.clone());
        let quote = "記事".repeat(8192);
        let first = format!("{quote}A");
        let second = format!("{quote}B");
        saved.add_text(&first).unwrap();
        saved.add_png(b"red", (1, 1), url.clone(), true).unwrap();
        saved.toggle_pinned(0).unwrap();
        let mut fresh = ShelfModel::temporary(state.clone());
        fresh.add_text(&first).unwrap();
        fresh.toggle_pinned(0).unwrap();
        fresh.add_png(b"red", (1, 1), url.clone(), true).unwrap();
        let copies = fresh.items().to_vec();
        let batch = fresh
            .hold_transfers(&HashSet::from([copies[0].id]))
            .unwrap();
        // Same length, different pixels. Same pixels, different source.
        // Same truncated title, different last byte.
        fresh.add_png(b"tan", (1, 1), url, true).unwrap();
        fresh.add_png(b"red", (1, 1), None, true).unwrap();
        fresh.add_text(&second).unwrap();
        let before = fresh.items().to_vec();
        let saved_json = fs::read(&state).unwrap();
        let blocker = state.with_extension("json.tmp");
        fs::create_dir(&blocker).unwrap();
        assert!(fresh.resume_saving(true).is_err());
        assert!(fresh.is_temporary());
        assert_eq!(fresh.items(), before);
        assert!(before.iter().all(ShelfItem::is_available));
        assert_eq!(fs::read(&state).unwrap(), saved_json);
        fs::remove_dir(blocker).unwrap();
        let selection = fresh.resume_saving_with_ids(true).unwrap();
        assert_eq!(
            selection,
            HashMap::from([
                (copies[0].id, saved.items()[0].id),
                (copies[1].id, saved.items()[1].id),
            ])
        );
        assert_eq!(fresh.items().len(), 5);
        assert_eq!(&fresh.items()[..3], &before[..3]);
        for (merged, original) in fresh.items()[3..].iter().zip(saved.items()) {
            assert_eq!(merged.id, original.id);
            assert_eq!(merged.path, original.path);
            assert!(merged.pinned && merged.is_available());
        }
        assert!(copies[0].is_available());
        assert!(!copies[1].is_available());
        fresh.release_transfers(Some(batch));
        assert!(!copies[0].is_available());
        assert_eq!(ShelfModel::load(state).unwrap().items(), fresh.items());
    }

    #[test]
    fn resuming_with_duplicates_allowed_retains_separate_captures() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let mut saved = ShelfModel::empty(state.clone());
        let mut fresh = ShelfModel::temporary(state.clone());
        for model in [&mut saved, &mut fresh] {
            model.add_text("note").unwrap();
            model.add_png(b"png", (2, 2), None, false).unwrap();
        }
        let expected = [fresh.items(), saved.items()].concat();
        fresh.resume_saving(false).unwrap();
        assert_eq!(fresh.items(), expected);
        assert_eq!(
            ShelfModel::load_with_deduplication(state, false)
                .unwrap()
                .items(),
            expected
        );
    }

    #[test]
    fn undo_keeps_readded_captures_and_restores_their_pins() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let mut model = ShelfModel::empty(state.clone());
        let add = |shelf: &mut ShelfModel| {
            let url = "https://example.org/meeting";
            shelf
                .add_png(b"image", (1, 1), Some(url.into()), true)
                .unwrap();
            shelf.add_remote_uri(url).unwrap();
            shelf.add_text("meeting").unwrap();
        };
        add(&mut model);
        for i in 0..3 {
            model.toggle_pinned(i).unwrap();
        }
        let originals = model.items().to_vec();
        let batch = model
            .hold_transfers(&HashSet::from([originals[2].id]))
            .unwrap();
        let mut removed = model.detach(|_| true).unwrap();
        add(&mut model);
        let new = model.items().to_vec();
        let blocker = state.with_extension("json.tmp");
        fs::create_dir(&blocker).unwrap();
        assert!(model.restore(&mut removed, true).is_err());
        assert_eq!(model.items(), new);
        assert_eq!(removed.items().len(), 3);
        assert!(originals.iter().all(ShelfItem::is_available));
        fs::remove_dir(blocker).unwrap();
        let ids = model.restore(&mut removed, true).unwrap();
        assert_eq!(model.items().len(), 3);
        assert_eq!(ids, new.iter().map(|row| row.id).collect::<Vec<_>>());
        assert!(removed.is_empty());
        assert!(
            model
                .items()
                .iter()
                .all(|row| row.pinned && row.is_available())
        );
        assert_eq!(ShelfModel::load(state).unwrap().items(), model.items());
        assert!(!originals[0].is_available() && !originals[1].is_available());
        assert!(originals[2].is_available());
        model.release_transfers(Some(batch));
        assert!(!originals[2].is_available());

        let mut removed = model.detach(|_| true).unwrap();
        add(&mut model);
        model.restore(&mut removed, false).unwrap();
        assert_eq!(model.items().len(), 6);
        assert!(model.items().iter().all(ShelfItem::is_available));
    }
}
