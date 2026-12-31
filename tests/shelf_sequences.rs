//! Replay a mixture of shelf operations against a plain list of expected
//! paths, pins and IDs. A failure names the seed and step for reproduction.
use std::collections::{HashMap, HashSet};
use std::fs;
use yeet::model::{ShelfModel, simplified_path};

fn picker(mut bits: u64) -> impl FnMut(usize) -> usize {
    move |limit| {
        bits ^= bits << 13;
        bits ^= bits >> 7;
        bits ^= bits << 17;
        (bits % limit as u64) as usize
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
