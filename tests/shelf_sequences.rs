//! Replay a mixture of shelf operations against a plain list of expected
//! paths, pins and IDs. A failure names the seed and step for reproduction.
use std::collections::{HashMap, HashSet};
use std::fs;
use yeet::model::{ShelfModel, simplified_path};

/// Repeatedly collect pictures, source links and clipboard images, then hand
/// them off or undo. Reopening the shelf must never turn a picture into a URL.
#[test]
fn pictures_and_their_sources_survive_mixed_operations() {
    const PICTURES: [(&[u8], i32); 2] = [
        (include_bytes!("../assets/icons/yeet-16.png"), 16),
        (include_bytes!("../assets/icons/yeet-64.png"), 64),
    ];
    let sources = [
        "https://example.org/results?a",
        "https://example.org/results?b",
    ];
    for seed in [67, 710, 162, 20270101] {
        let mut pick = picker(seed);
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let mut model = ShelfModel::empty(state.clone());
        // 0..4 are two pictures from each page, 4..6 are clipboard
        // pictures, and 6..8 are shortcuts to those same two pages.
        let mut expected = Vec::new();
        for step in 0..250 {
            let case = format!("seed {seed}, step {step}");
            let index = pick(expected.len() + 1);
            match pick(10) {
                0..=4 => {
                    let kind = pick(8);
                    let report = if kind >= 6 {
                        model.add_remote_uri_report(sources[kind - 6])
                    } else {
                        let (bytes, size) = PICTURES[kind % 2];
                        let source = sources.get(kind / 2).map(|s| s.to_string());
                        model.add_png(bytes, (size, size), source, true)
                    }
                    .unwrap();
                    if let Some((_, id, _)) = expected.iter().find(|(k, _, _)| *k == kind) {
                        assert_eq!(report.duplicate_ids, [*id], "{case}");
                        assert!(report.added_ids.is_empty(), "{case}");
                    } else {
                        assert_eq!(report.added_ids.len(), 1, "{case}");
                        expected.insert(0, (kind, report.added_ids[0], false));
                    }
                }
                5 => model = ShelfModel::load(state.clone()).unwrap(),
                6 => {
                    let changed = model.toggle_pinned(index).unwrap();
                    assert_eq!(changed, index < expected.len(), "{case}");
                    if let Some((_, _, pin)) = expected.get_mut(index) {
                        *pin = !*pin;
                    }
                }
                7 => {
                    model.clear_unpinned().unwrap();
                    expected.retain(|(_, _, pin)| *pin);
                }
                _ if index < expected.len() => {
                    let (_, id, _) = expected[index];
                    let path = model.items()[index].path.clone();
                    let mut removed = model.detach(|item| item.id == id).unwrap();
                    assert!(path.is_file(), "{case}");
                    if pick(2) == 0 {
                        assert_eq!(model.restore(&mut removed, true).unwrap(), [id], "{case}");
                    } else {
                        model.discard(removed);
                        assert!(!path.exists(), "{case}");
                        expected.remove(index);
                    }
                }
                _ => {}
            }
            assert_eq!(model.items().len(), expected.len(), "{case}");
            for (item, &(kind, id, pin)) in model.items().iter().zip(&expected) {
                assert_eq!((item.id, item.pinned), (id, pin), "{case}");
                let bytes = fs::read(&item.path).unwrap();
                if kind < 6 {
                    assert_eq!(bytes, PICTURES[kind % 2].0, "{case}");
                    assert_eq!(
                        item.source_uri.as_deref(),
                        sources.get(kind / 2).copied(),
                        "{case}"
                    );
                    assert_eq!(item.shortcut_uri(), None, "{case}");
                } else {
                    let url = sources[kind - 6];
                    assert_eq!(item.shortcut_uri(), Some(url), "{case}");
                    assert_eq!(
                        bytes,
                        format!("[InternetShortcut]\nURL={url}\n").as_bytes(),
                        "{case}"
                    );
                }
            }
        }
        model.clear_all().unwrap();
        assert_eq!(
            fs::read_dir(dir.path().join("snippets")).unwrap().count(),
            0,
            "seed {seed}"
        );
    }
}

fn picker(mut bits: u64) -> impl FnMut(usize) -> usize {
    move |limit| {
        bits ^= bits << 13;
        bits ^= bits >> 7;
        bits ^= bits << 17;
        (bits % limit as u64) as usize
    }
}

#[test]
fn repeated_temporary_shelves_keep_the_right_captures_and_pins() {
    let picture = include_bytes!("../assets/icons/yeet-16.png");
    let url = "https://example.org/photo?album=weekend";
    for seed in [714, 20270102, 7319] {
        let mut pick = picker(seed);
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shelf.json");
        let mut saved = ShelfModel::empty(state.clone());
        for step in 0..50 {
            let case = format!("seed {seed}, step {step}");
            let mut incoming = ShelfModel::temporary(state.clone());
            for _ in 0..pick(12) {
                let kind = pick(6);
                match kind {
                    0..=2 => incoming.add_text_report(&format!("Quote\n{kind}"), true),
                    3 => incoming.add_remote_uri_report(url),
                    _ => incoming.add_png(picture, (16, 16), (kind == 4).then(|| url.into()), true),
                }
                .unwrap();
                if pick(2) == 0 {
                    incoming
                        .toggle_pinned(pick(incoming.items().len()))
                        .unwrap();
                }
            }
            let mut expected = saved.items().to_vec();
            if pick(6) == 0 {
                incoming.end_session();
            } else {
                let mut replacements = HashMap::new();
                for new in incoming.items().iter().rev() {
                    let bytes = fs::read(&new.path).unwrap();
                    if let Some(old) = expected.iter_mut().find(|row| {
                        row.source_uri == new.source_uri
                            && row.mime_type == new.mime_type
                            && fs::read(&row.path).unwrap() == bytes
                    }) {
                        replacements.insert(new.id, old.id);
                        old.pinned |= new.pinned;
                    } else {
                        expected.insert(0, new.clone());
                    }
                }
                if pick(4) == 0 {
                    let blocker = state.with_extension("json.tmp");
                    fs::create_dir(&blocker).unwrap();
                    assert!(incoming.resume_saving(true).is_err(), "{case}");
                    assert!(
                        incoming.items().iter().all(|row| row.is_available()),
                        "{case}"
                    );
                    fs::remove_dir(blocker).unwrap();
                }
                let merged = incoming.resume_saving_with_ids(true).unwrap();
                assert_eq!(merged, replacements, "{case}");
                assert_eq!(incoming.items(), expected, "{case}");
            }
            saved = ShelfModel::load(state.clone()).unwrap();
            assert_eq!(saved.items(), expected, "{case}");
            if pick(3) == 0 {
                saved.clear_unpinned().unwrap();
            }
            if !saved.items().is_empty() {
                saved.toggle_pinned(pick(saved.items().len())).unwrap();
            }
        }
        saved.clear_all().unwrap();
        assert_eq!(
            fs::read_dir(dir.path().join("snippets")).unwrap().count(),
            0,
            "seed {seed}"
        );
    }
}

#[test]
fn original_files_and_shelf_order_survive_mixed_operations() {
    for seed in [64, 65, 66, 732] {
        let mut pick = picker(seed);
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..12)
            .map(|i| {
                let path = dir.path().join(format!("第 {i} 版 🍵.txt"));
                fs::write(&path, vec![i; i as usize]).unwrap();
                simplified_path(path.canonicalize().unwrap())
            })
            .collect();
        let state = dir.path().join("shelf.json");
        let mut model = ShelfModel::empty(state.clone());
        let mut expected = Vec::new();
        for step in 0..2000 {
            let case = format!("seed {seed}, step {step}");
            let index = pick(expected.len() + 1);
            match pick(10) {
                0..=3 => {
                    let path = paths[pick(paths.len())].clone();
                    let missing = dir.path().join("missing");
                    let report = model
                        .add_paths_report([path.clone(), missing, path.clone()])
                        .unwrap();
                    assert_eq!(report.rejected, 1, "{case}");
                    if expected.iter().any(|(p, _, _)| p == &path) {
                        assert_eq!(report.added, 0, "{case}");
                    } else {
                        assert_eq!(report.added, 1, "{case}");
                        expected.insert(0, (path, false, report.added_ids[0]));
                    }
                }
                4 => {
                    let toggled = model.toggle_pinned(index).unwrap();
                    assert_eq!(toggled, index < expected.len(), "{case}");
                    if let Some((_, pinned, _)) = expected.get_mut(index) {
                        *pinned = !*pinned;
                    }
                }
                5 => model = ShelfModel::load(state.clone()).unwrap(),
                6 => {
                    // No item should be lost on a cancelled or stale drag.
                    assert_eq!(
                        model.remove_after_drop(&[expected.len()]).unwrap(),
                        0,
                        "{case}"
                    );
                }
                action => {
                    let removed: HashSet<_> = expected
                        .iter()
                        .enumerate()
                        .filter(|(i, (_, pinned, _))| match action {
                            7 => *i == index,             // Delete one, even a pin.
                            8 => !pinned && pick(2) == 0, // Hand off a selection.
                            _ => !pinned,                 // Clear unpinned.
                        })
                        .map(|(_, (_, _, id))| *id)
                        .collect();
                    let mut batch = model.detach(|item| removed.contains(&item.id)).unwrap();
                    assert_eq!(batch.is_empty(), removed.is_empty(), "{case}");
                    if pick(2) == 0 {
                        let restored = model.restore(&mut batch, true).unwrap();
                        assert_eq!(restored.len(), removed.len(), "{case}");
                        assert!(batch.is_empty(), "{case}");
                    } else {
                        model.discard(batch);
                        expected.retain(|(_, _, id)| !removed.contains(id));
                    }
                }
            }
            let actual: Vec<_> = model
                .items()
                .iter()
                .map(|item| (item.path.clone(), item.pinned, item.id))
                .collect();
            assert_eq!(actual, expected, "{case}");
        }
        for (i, path) in paths.iter().enumerate() {
            assert_eq!(fs::read(path).unwrap(), vec![i as u8; i], "seed {seed}");
        }
    }
}

#[test]
fn undo_tracks_originals_through_renames_partial_restores_and_reused_names() {
    for seed in [78, 205, 1667, 9075] {
        let mut pick = picker(seed);
        let temp = tempfile::tempdir().unwrap();
        let dir = simplified_path(temp.path().canonicalize().unwrap());
        let mut model = ShelfModel::in_memory();
        let mut expected = Vec::new();
        for i in 0..8 {
            let path = dir.join(i.to_string());
            fs::write(&path, [i]).unwrap();
            let id = model.add_paths_report([path.clone()]).unwrap().added_ids[0];
            expected.insert(0, (path, id, false, i));
        }
        for step in 0..500 {
            let case = format!("seed {seed}, step {step}");
            let count = expected.len();
            let index = pick(count);
            let (path, _, pinned, _) = &mut expected[index];
            match pick(4) {
                0 => {
                    model.toggle_pinned(index).unwrap();
                    *pinned = !*pinned;
                }
                1 => {
                    let new = dir.join(format!("改名 {step}"));
                    fs::rename(&*path, &new).unwrap();
                    let changes = HashMap::from([(path.clone(), Some(new.clone()))]);
                    assert!(
                        model.update_originals(&changes, true).unwrap().is_empty(),
                        "{case}"
                    );
                    *path = new;
                }
                _ => {
                    let trash = dir.join("trash");
                    fs::rename(&*path, &trash).unwrap();
                    let mut batch = if pick(2) == 0 {
                        model.detach(|_| true).unwrap()
                    } else {
                        model
                            .update_originals(&HashMap::from([(path.clone(), None)]), true)
                            .unwrap()
                    };
                    if pick(2) == 0 {
                        fs::write(&*path, "different").unwrap();
                    }
                    model.restore(&mut batch, true).unwrap();
                    assert_eq!(batch.items().len(), 1, "{case}");
                    assert_eq!(model.items().len(), count - 1, "{case}");
                    if path.exists() {
                        fs::remove_file(&*path).unwrap();
                    }
                    fs::rename(trash, &*path).unwrap();
                    model.restore(&mut batch, true).unwrap();
                    assert!(batch.is_empty(), "{case}");
                }
            }
            assert_eq!(model.items().len(), expected.len(), "{case}");
            for (item, (path, id, pinned, content)) in model.items().iter().zip(&expected) {
                assert_eq!(
                    (&item.path, item.id, item.pinned),
                    (path, *id, *pinned),
                    "{case}"
                );
                assert_eq!(fs::read(path).unwrap(), [*content], "{case}");
            }
        }
    }
}
