use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    System,
    English,
    Japanese,
}

static CURRENT_LANGUAGE: AtomicU8 = AtomicU8::new(0);

pub fn set_language(language: Language) {
    let resolved = match language {
        Language::System => system_language(),
        language => language,
    };
    CURRENT_LANGUAGE.store(
        if resolved == Language::Japanese { 1 } else { 0 },
        Ordering::Relaxed,
    );
}

pub fn tr(key: &str) -> &'static str {
    if CURRENT_LANGUAGE.load(Ordering::Relaxed) == 1 {
        japanese(key)
    } else {
        english(key)
    }
}

fn system_language() -> Language {
    let is_japanese = ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .map_or_else(platform_is_japanese, |value| {
            value.to_ascii_lowercase().starts_with("ja")
        });
    if is_japanese {
        Language::Japanese
    } else {
        Language::English
    }
}

/// Windows sets no locale variables; ask for the display language.
#[cfg(windows)]
fn platform_is_japanese() -> bool {
    // The low ten bits of a LANGID are the primary language; 0x11 is Japanese.
    unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 0x11 }
}

#[cfg(not(windows))]
fn platform_is_japanese() -> bool {
    false
}

fn english(key: &str) -> &'static str {
    match key {
        "shelf_title" => "Yeet file shelf",
        "shelf_description" => {
            "Temporary files and snippets. Use the arrow keys to navigate items."
        }
        "hide_shelf" => "Hide shelf",
        "shelf_items" => "Shelf items",
        "shelf_items_help" => {
            "Use Up, Down, Home or End to navigate. Hold Shift to select multiple items."
        }
        "drop_here" => "Drop files, folders or text here",
        "drag_copy" => "Drag to copy. Start with Shift to allow a move.",
        "drag_pinned" => "Drags that include pinned items always copy.",
        "empty_help" => "The shelf is empty. Drop files, folders or text here.",
        "shelf_actions" => "Shelf actions",
        "wayland_mode" => "Wayland layer shell",
        "windows_mode" => "Windows native",
        "fallback_mode" => "Fallback window",
        "clear_unpinned" => "Remove all unpinned items from shelf",
        "restore_items" => "Restore to shelf (Ctrl+Z, 5 min)",
        "undo" => "Undo",
        "drag_all" => "Drag all items",
        "tray_tooltip_one" => "Yeet — {count} item on the shelf",
        "tray_tooltip_many" => "Yeet — {count} items on the shelf",
        "missing_file" => "The original is no longer here",
        "missing_short" => "Missing",
        "missing_hint" => "Original missing. Restore it, then press Ctrl+Z here within 5 min.",
        "empty_file" => "This file is empty",
        "ready_to_restore" => "Restore to shelf (Ctrl+Z)",
        "different_file" => "Different file. Restore the original or add this file again.",
        "restore_summary" => "Restored {restored}/{total}",
        "close" => "Close",
        "clipboard_empty" => "No files, text or image to capture",
        "restore_missing" => "Undo in Files, then press Ctrl+Z here within 5 min.",
        "drag_left" => "Drag to the left edge to show the shelf.",
        "drag_right" => "Drag to the right edge to show the shelf.",
        "capture_clipboard" => "Capture clipboard",
        "settings" => "Settings",
        "pin_item" => "Pin item",
        "unpin_item" => "Unpin item",
        "preview_item" => "Preview item",
        "remove_item" => "Remove from shelf",
        "item_actions" => "Item actions",
        "preview" => "Preview",
        "preview_failed" => "Could not preview this item",
        "preview_unreadable" => {
            "Check that the file still exists and you have permission to read it."
        }
        "preview_image_invalid" => "The image may be damaged or in an unsupported format.",
        "preview_truncated" => "Preview truncated",
        "settings_title" => "Yeet Settings",
        "system" => "System",
        "light" => "Light",
        "dark" => "Dark",
        "english" => "English",
        "japanese" => "Japanese",
        "summon_on_drag" => "Show while dragging",
        "summon_on_drag_hint" => {
            "Reveal the shelf as soon as a drag starts anywhere, without aiming at the screen edge first."
        }
        "summon_on_drag_unavailable" => {
            "This session cannot report drags that start elsewhere. Drag to the screen edge to reveal the shelf."
        }
        "hide_when_empty" => "Hide when empty",
        "restore_shelf" => "Restore shelf at launch",
        "deduplicate_items" => "Ignore duplicate items",
        "stack_multi_drop" => "Select items dropped together",
        "start_session" => "Start with the session",
        "edge_width" => "Edge width (px)",
        "shelf_opacity" => "Shelf opacity (%)",
        "move_shelf" => "Drag to move the shelf",
        "shelf_opacity_hint" => {
            "How opaque the shelf background is. Lower values let the window underneath show through."
        }
        "screen_edge" => "Screen edge",
        "left" => "Left",
        "right" => "Right",
        "disabled_outputs" => "Disabled outputs",
        "theme" => "Theme",
        "language" => "Language",
        "reduced_motion" => "Reduce motion",
        "global_hotkey" => "Global shortcut",
        "global_hotkey_hint" => "Use Ctrl, Alt, Shift, or Win plus one key",
        "global_hotkey_invalid" => "Invalid shortcut",
        "global_hotkey_conflict" => "This shortcut is already used or reserved.",
        "global_hotkey_restored" => "The previous shortcut is still active.",
        "global_hotkey_rollback_failed" => "The previous shortcut could not be restored.",
        "global_hotkey_unavailable" => "Global shortcut registration is unavailable.",
        "apply" => "Apply",
        "open" => "Open",
        "reveal" => "Reveal in file manager",
        "copy_path" => "Copy path",
        "copy_content" => "Copy contents",
        "copy_selection" => "Copy selection",
        "show_hide" => "Show / Hide",
        "clear" => "Clear",
        "quit" => "Quit",
        "image_snippet" => "Image snippet",
        _ => "",
    }
}

fn japanese(key: &str) -> &'static str {
    match key {
        "shelf_title" => "Yeet の棚",
        "shelf_description" => {
            "ファイルやスニペットを一時保管します。矢印キーで項目を移動できます。"
        }
        "hide_shelf" => "棚を隠す",
        "shelf_items" => "棚の項目",
        "shelf_items_help" => "上下・Home・Endキーで移動し、Shiftキーで複数選択できます。",
        "drop_here" => "ファイル、フォルダー、文章をここにドロップ",
        "drag_copy" => "ドラッグでコピー。Shiftを押しながら始めると移動もできます。",
        "drag_pinned" => "ピン留めした項目を含む場合は常にコピーします。",
        "empty_help" => "棚は空です。ファイル、フォルダー、文章をここにドロップしてください。",
        "shelf_actions" => "棚の操作",
        "wayland_mode" => "Wayland layer shell",
        "windows_mode" => "Windows ネイティブ",
        "fallback_mode" => "フォールバックウィンドウ",
        "clear_unpinned" => "ピン留めしていない項目をすべて棚から外す",
        "restore_items" => "棚に戻す (Ctrl+Z・5分以内)",
        "undo" => "戻す",
        "drag_all" => "すべてをドラッグ",
        "tray_tooltip_one" => "Yeet — 棚に{count}件",
        "tray_tooltip_many" => "Yeet — 棚に{count}件",
        "missing_file" => "元の場所にファイルがありません",
        "missing_short" => "原本なし",
        "missing_hint" => "原本がありません。元に戻して5分以内に棚で Ctrl+Z",
        "empty_file" => "ファイルは空です",
        "ready_to_restore" => "棚に戻す (Ctrl+Z)",
        "different_file" => "同名の別ファイルです。原本を戻すか、新たに棚へ追加してください。",
        "restore_summary" => "{total} 件中 {restored} 件復元",
        "close" => "閉じる",
        "clipboard_empty" => "取り込めるファイル、文章、画像がありません",
        "restore_missing" => "ファイルを元に戻し、5分以内に棚で Ctrl+Z",
        "drag_left" => "左端にドラッグすると棚が開きます。",
        "drag_right" => "右端にドラッグすると棚が開きます。",
        "capture_clipboard" => "クリップボードを取り込む",
        "settings" => "設定",
        "pin_item" => "項目をピン留め",
        "unpin_item" => "ピン留めを解除",
        "preview_item" => "項目をプレビュー",
        "remove_item" => "棚から外す",
        "item_actions" => "項目の操作",
        "preview" => "プレビュー",
        "preview_failed" => "プレビューできませんでした",
        "preview_unreadable" => "ファイルがあることと、読み取り権限を確認してください。",
        "preview_image_invalid" => "画像が壊れているか、対応していない形式です。",
        "preview_truncated" => "プレビューはここまでです",
        "settings_title" => "Yeet 設定",
        "system" => "システム",
        "light" => "ライト",
        "dark" => "ダーク",
        "english" => "英語",
        "japanese" => "日本語",
        "summon_on_drag" => "ドラッグ中に自動で表示",
        "summon_on_drag_hint" => {
            "どこかでドラッグを始めた時点で棚を表示します。画面端まで運ぶ必要はありません。"
        }
        "summon_on_drag_unavailable" => {
            "このセッションでは他アプリのドラッグ開始を検出できません。画面端までドラッグすると棚が出ます。"
        }
        "hide_when_empty" => "空になったら隠す",
        "restore_shelf" => "起動時に棚を復元",
        "deduplicate_items" => "重複項目を追加しない",
        "stack_multi_drop" => "一緒に置いた項目をまとめて選択",
        "start_session" => "ログイン時に起動",
        "edge_width" => "画面端の幅 (px)",
        "shelf_opacity" => "棚の不透明度 (%)",
        "move_shelf" => "ドラッグして棚を移動",
        "shelf_opacity_hint" => "棚の背景の不透明度です。小さくすると下のウィンドウが透けます。",
        "screen_edge" => "表示する画面端",
        "left" => "左",
        "right" => "右",
        "disabled_outputs" => "無効にする出力",
        "theme" => "テーマ",
        "language" => "言語",
        "reduced_motion" => "動きを減らす",
        "global_hotkey" => "グローバルショートカット",
        "global_hotkey_hint" => "Ctrl、Alt、Shift、Winのいずれかと1つのキーを指定",
        "global_hotkey_invalid" => "ショートカットが無効です",
        "global_hotkey_conflict" => "このショートカットは使用中または予約済みです。",
        "global_hotkey_restored" => "以前のショートカットは引き続き有効です。",
        "global_hotkey_rollback_failed" => "以前のショートカットを復元できませんでした。",
        "global_hotkey_unavailable" => "グローバルショートカットを登録できません。",
        "apply" => "適用",
        "open" => "開く",
        "reveal" => "ファイルマネージャーで表示",
        "copy_path" => "パスをコピー",
        "copy_content" => "内容をコピー",
        "copy_selection" => "選択項目をコピー",
        "show_hide" => "表示・非表示",
        "clear" => "クリア",
        "quit" => "終了",
        "image_snippet" => "画像スニペット",
        _ => english(key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: &[&str] = &[
        "shelf_title",
        "shelf_description",
        "hide_shelf",
        "shelf_items",
        "shelf_items_help",
        "drop_here",
        "drag_copy",
        "drag_pinned",
        "empty_help",
        "shelf_actions",
        "wayland_mode",
        "windows_mode",
        "fallback_mode",
        "clear_unpinned",
        "restore_items",
        "undo",
        "drag_all",
        "tray_tooltip_one",
        "tray_tooltip_many",
        "missing_file",
        "missing_short",
        "missing_hint",
        "empty_file",
        "ready_to_restore",
        "different_file",
        "restore_summary",
        "close",
        "clipboard_empty",
        "restore_missing",
        "drag_left",
        "drag_right",
        "capture_clipboard",
        "settings",
        "pin_item",
        "unpin_item",
        "preview_item",
        "remove_item",
        "item_actions",
        "preview",
        "preview_failed",
        "preview_unreadable",
        "preview_image_invalid",
        "preview_truncated",
        "settings_title",
        "system",
        "light",
        "dark",
        "english",
        "japanese",
        "summon_on_drag",
        "summon_on_drag_hint",
        "summon_on_drag_unavailable",
        "hide_when_empty",
        "restore_shelf",
        "deduplicate_items",
        "stack_multi_drop",
        "start_session",
        "edge_width",
        "shelf_opacity",
        "move_shelf",
        "shelf_opacity_hint",
        "screen_edge",
        "left",
        "right",
        "disabled_outputs",
        "theme",
        "language",
        "reduced_motion",
        "global_hotkey",
        "global_hotkey_hint",
        "global_hotkey_invalid",
        "global_hotkey_conflict",
        "global_hotkey_restored",
        "global_hotkey_rollback_failed",
        "global_hotkey_unavailable",
        "apply",
        "open",
        "reveal",
        "copy_path",
        "copy_content",
        "copy_selection",
        "show_hide",
        "clear",
        "quit",
        "image_snippet",
    ];

    #[test]
    fn every_ui_key_has_english_and_japanese_text() {
        for key in KEYS {
            assert!(!english(key).is_empty(), "missing English key: {key}");
            assert!(!japanese(key).is_empty(), "missing Japanese key: {key}");
        }
    }
}
