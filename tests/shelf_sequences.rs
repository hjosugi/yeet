//! Replay a mixture of shelf operations against a plain list of expected
//! paths, pins and IDs. A failure names the seed and step for reproduction.
use std::collections::HashSet;
use std::fs;
use yeet::model::ShelfModel;

#[test]
fn original_files_and_shelf_order_survive_mixed_operations() {
    for seed in [64, 65, 66, 732] {
        let mut bits = seed as u64;
        let mut pick = |limit: usize| {
            bits ^= bits << 13;
            bits ^= bits >> 7;
            bits ^= bits << 17;
            (bits % limit as u64) as usize
        };
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..12)
            .map(|i| {
                let path = dir.path().join(format!("第 {i} 版 🍵.txt"));
                fs::write(&path, vec![i; i as usize]).unwrap();
                path.canonicalize().unwrap()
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
