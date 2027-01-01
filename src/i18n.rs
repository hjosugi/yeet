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
    translations(key)[usize::from(CURRENT_LANGUAGE.load(Ordering::Relaxed))]
}

fn system_language() -> Language {
    resolve_language(
        ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"].map(|key| std::env::var(key).ok()),
        platform_is_japanese,
    )
}

fn resolve_language(locales: [Option<String>; 4], fallback: impl FnOnce() -> bool) -> Language {
    let is_japanese = locales
        .iter()
        .flatten()
        .map(|value| value.trim())
        .find(|value| !value.is_empty())
        .map_or_else(fallback, |value| {
            value
                .split(['_', '-', '.', ':', '@'])
                .next()
                .is_some_and(|code| code.eq_ignore_ascii_case("ja"))
        });
    if is_japanese {
        Language::Japanese
    } else {
        Language::English
    }
}

pub fn shelf_count(count: usize) -> String {
    let key = if count == 1 {
        "tray_tooltip_one"
    } else {
        "tray_tooltip_many"
    };
    tr(key).replace("{count}", &count.to_string())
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

// Each entry requires both languages. Generate the test cases from the
// same entries so a new message cannot bypass the placeholder check.
macro_rules! messages {
    ($($key:literal => ($english:literal, $japanese:literal $(,)?)),* $(,)?) => {
        fn translations(key: &str) -> [&'static str; 2] {
            match key {
                $($key => [$english, $japanese],)*
                _ => ["", ""],
            }
        }

        #[cfg(test)]
        const KEYS: &[&str] = &[$($key,)*];
    };
}

messages! {
    "shelf_title" => ("Yeet file shelf", "Yeet の棚"),
    "shelf_description" => (
        "Temporary files and snippets. Use the arrow keys to navigate items.",
        "ファイルやスニペットを一時保管します。矢印キーで項目を移動できます。",
    ),
    "hide_shelf" => ("Hide shelf", "棚を隠す"),
    "hide" => ("Hide", "隠す"),
    "reopen_left" => ("Click the left screen edge to reopen.", "画面の左端をクリックして再表示"),
    "reopen_right" => ("Click the right screen edge to reopen.", "画面の右端をクリックして再表示"),
    "already_here" => ("Already on the shelf", "すでに棚にあります"),
    "shelf_items" => ("Shelf items", "棚の項目"),
    "shelf_items_help" => (
        "Use Up, Down, Home or End to navigate. Hold Shift to select multiple items. Ctrl+A selects all. Ctrl+C copies the selection.",
        "上下・Home・End キーで移動し、Shift キーで複数選択できます。Ctrl+A で全選択、Ctrl+C で選択した項目をコピーします。",
    ),
    "drop_here" => (
        "Drop files, folders, pictures, links or text here",
        "ファイル、フォルダー、画像、\nリンク、文章をここにドロップ",
    ),
    "drag_copy" => (
        "Drag to copy. Start with Shift to allow a move.",
        "コピーします。移動は Shift を押しながら開始します。",
    ),
    "drag_pinned" => (
        "Drags that include pinned items always copy.",
        "ピン留めした項目を含む場合は常にコピーします。",
    ),
    "drag_result" => (
        "Sent items leave the shelf unless pinned.",
        "渡した後はピン留めした項目だけが棚に残ります。",
    ),
    "drag_as_files" => ("Send as files", "ファイルとして渡す"),
    "drag_attachment_hint" => ("Dragging may attach a file.", "ドラッグすると添付ファイルになる場合があります。"),
    "drag_count" => ("{count} items", "{count}件"),
    "mixed_files" => (
        "Mixed items are shared as files. To paste into a message, select only text and links.",
        "まとめてファイルとして渡します。本文に貼るには文章とリンクだけを選んでください。",
    ),
    "next_pin" => ("Next pin", "次のピンへ"),
    "next_pin_hint" => ("Go to the next pinned item", "次のピン留め項目に移動"),
    "empty_help" => (
        "The shelf is empty. Drop files, folders, pictures, links or text here.",
        "棚は空です。ファイル、フォルダー、画像、リンク、文章をここにドロップしてください。",
    ),
    "shelf_actions" => ("Shelf actions", "棚の操作"),
    "wayland_mode" => ("Wayland layer shell", "Wayland layer shell"),
    "windows_mode" => ("Windows native", "Windows ネイティブ"),
    "fallback_mode" => ("Fallback window", "フォールバックウィンドウ"),
    "clear_unpinned" => (
        "Remove all unpinned items from shelf",
        "ピン留めしていない項目をすべて棚から外す",
    ),
    "clear_unpinned_count" => ("Clear unpinned\n(all {count})", "ピンなしを外す\n(全{count}件)"),
    "restore_items" => ("Restore to shelf (Ctrl+Z, 5 min)", "棚に戻す (Ctrl+Z・5分以内)"),
    "undo_session" => (
        "If the shelf hides, reopen it before pressing Ctrl+Z. Quitting Yeet clears undo history.",
        "棚が隠れたら、開き直してから Ctrl+Z を押します。Yeet を終了すると元に戻せなくなります。",
    ),
    "undo" => ("Undo", "戻す"),
    "undo_previous" => ("Undo earlier", "前の分を戻す"),
    "drag_all" => ("Drag all items", "すべてをドラッグ"),
    "drag_selected_hint" => (
        "For just the selection, drag a selected row.",
        "選んだ分だけ渡すには、選択中の行をドラッグします。",
    ),
    "tray_tooltip_one" => ("Yeet — {count} item on the shelf", "Yeet — 棚に{count}件"),
    "tray_tooltip_many" => ("Yeet — {count} items on the shelf", "Yeet — 棚に{count}件"),
    "missing_file" => ("The original is no longer here", "元の場所にファイルがありません"),
    "missing_short" => ("Missing", "原本なし"),
    "missing_hint" => (
        "Original missing. Within 5 min of removal, put it back and press Ctrl+Z here.",
        "原本がありません。棚から消えて5分以内に原本を戻し、棚で Ctrl+Z",
    ),
    "empty_file" => ("This file is empty", "ファイルは空です"),
    "ready_to_restore" => ("Restore to shelf (Ctrl+Z)", "棚に戻す (Ctrl+Z)"),
    "different_file" => (
        "Different file. Restore the original or add this file again.",
        "同名の別ファイルです。原本を戻すか、新たに棚へ追加してください。",
    ),
    "restore_summary" => ("Restored {restored}/{total}", "{total} 件中 {restored} 件復元"),
    "close" => ("Close", "閉じる"),
    "clipboard_empty" => (
        "Nothing to add from the clipboard",
        "クリップボードから追加できるものがありません",
    ),
    "restore_missing" => (
        "Within 5 min of removal, undo the move in your file manager and press Ctrl+Z here.",
        "棚から消えて5分以内にファイルを元の場所に戻し、棚で Ctrl+Z",
    ),
    "drag_left" => (
        "Click or drag to the left edge to show the shelf.",
        "左端をクリックするか、左端にドラッグすると棚が開きます。",
    ),
    "drag_right" => (
        "Click or drag to the right edge to show the shelf.",
        "右端をクリックするか、右端にドラッグすると棚が開きます。",
    ),
    "capture_clipboard" => ("Paste from clipboard to shelf", "クリップボードから棚に貼り付け"),
    "settings" => ("Settings", "設定"),
    "pin_item" => ("Pin to keep after dragging", "ピン留めして、渡した後も棚に残す"),
    "unpin_item" => ("Unpin item", "ピン留めを解除"),
    "pin_failed" => (
        "Couldn’t save the pin change. Try again.",
        "ピン留めの変更を保存できませんでした。もう一度お試しください。",
    ),
    "add_failed" => (
        "Couldn’t save to the shelf. Try adding again.",
        "棚に保存できません。もう一度追加してください。",
    ),
    "remove_failed" => (
        "Couldn’t remove from the shelf. Try again.",
        "棚から外せません。もう一度お試しください。",
    ),
    "sent_removal_failed" => (
        "Sent, but still on the shelf. Remove it here if needed.",
        "相手に渡しましたが、棚に残っています。必要なら棚から外してください。",
    ),
    "undo_failed" => (
        "Couldn’t restore the items. Try Undo again.",
        "棚に戻せません。もう一度取り消してください。",
    ),
    "setting_failed" => (
        "Couldn’t save the change. Try again.",
        "変更を保存できませんでした。もう一度お試しください。",
    ),
    "unpin_result" => (
        "After unpinning, the next drop removes it from the shelf.",
        "解除後は次に渡すと棚から外れます。",
    ),
    "pin_reference" => (
        "Keep the original. A pin stores no copy.",
        "原本が必要です。コピーは作りません。",
    ),
    "pin_saved" => (
        "Restoring the shelf at launch brings back all remaining items, including pins.",
        "起動時に棚を復元すると、ピン留めの有無にかかわらず棚に残した項目がすべて戻ります。",
    ),
    "pin_temporary" => (
        "Temporary pins last until you quit Yeet.",
        "一時棚のピンは Yeet 終了までです。",
    ),
    "preview_item" => ("Preview item", "項目をプレビュー"),
    "previous_image" => ("Previous image", "前の画像"),
    "next_image" => ("Next image", "次の画像"),
    "preview_path_hint" => (
        "Ctrl+C copies only this file. Text fields get its path.",
        "Ctrl+C で表示中の1件だけをコピー（本文にはパス）",
    ),
    "preview_image_hint" => ("Ctrl+C copies the image.", "Ctrl+C で画像をコピーできます。"),
    "preview_text_hint" => (
        "Ctrl+C copies the selected text or the full text.",
        "Ctrl+C で選択した部分か全文をコピーできます。",
    ),
    "preview_selection_hint" => ("Ctrl+C copies the selection.", "Ctrl+C で選択範囲をコピーできます。"),
    "preview_source_hint" => (
        "Ctrl+C copies the image or selected URL text.",
        "Ctrl+C で画像か URL の選択部分をコピーできます。",
    ),
    "path_copied" => ("Path copied", "パスをコピーしました"),
    "file_and_path_copied" => ("File and path copied", "ファイルとパス コピー済"),
    "link_copied" => ("URL copied", "URLをコピーしました"),
    "links_copied" => ("URLs copied", "URLをコピーしました"),
    "text_links_copied" => ("Text and URLs copied", "文章とURLをコピー済み"),
    "copied_as_files" => ("Copied as files", "ファイルでコピー完了"),
    "selection_copied" => ("Selection copied", "選択範囲をコピーしました"),
    "image_copied" => ("Image copied", "画像をコピーしました"),
    "text_copied" => ("Text copied", "文章をコピーしました"),
    "file_copied" => ("File copied", "ファイルをコピー済み"),
    "files_copied" => ("Files copied", "ファイルをコピー済み"),
    "remove_one" => ("Remove only this item from the shelf", "この1件だけを棚から外す"),
    "remove_item" => ("Remove from shelf", "棚から外す"),
    "item_actions" => ("Item actions", "項目の操作"),
    "preview" => ("Preview", "プレビュー"),
    "preview_failed" => ("Could not preview this item", "プレビューできませんでした"),
    "preview_unreadable" => (
        "Check that the file still exists and you have permission to read it.",
        "ファイルがあることと、読み取り権限を確認してください。",
    ),
    "preview_image_invalid" => (
        "The image may be damaged or in an unsupported format.",
        "画像が壊れているか、対応していない形式です。",
    ),
    "preview_truncated" => ("Partial preview", "一部のみ表示"),
    "preview_read_more" => (
        "To read the rest, right-click the item on the shelf and choose Open.",
        "続きは棚の項目を右クリックして「開く」で読めます。",
    ),
    "settings_title" => ("Yeet Settings", "Yeet 設定"),
    "system" => ("System", "システム"),
    "light" => ("Light", "ライト"),
    "dark" => ("Dark", "ダーク"),
    "english" => ("English", "English"),
    "japanese" => ("日本語", "日本語"),
    "summon_on_drag" => ("Show while dragging", "ドラッグ中に自動で表示"),
    "summon_on_drag_hint" => (
        "Show the shelf at the chosen edge as soon as a drag starts. When off, drag to that edge to open it.",
        "ドラッグを始めると、設定した画面端に棚が出ます。オフでもその端までドラッグすると開きます。",
    ),
    "summon_on_drag_unavailable" => (
        "This session cannot report drags that start elsewhere. Drag to the screen edge to reveal the shelf.",
        "このセッションでは他アプリのドラッグ開始を検出できません。画面端までドラッグすると棚が出ます。",
    ),
    "hide_when_empty" => ("Hide shortly after emptying", "空になって少し待ってから隠す"),
    "restore_shelf" => ("Restore shelf at launch", "起動時に棚を復元"),
    "restore_shelf_hint" => (
        "Restore all items left on the shelf, pinned or not. Undo history expires on quit.",
        "ピン留めの有無にかかわらず、棚に残した項目をすべて復元します。取り消し履歴は終了時に消えます。",
    ),
    "restore_off" => (
        "Next time, Yeet starts with an empty temporary shelf. Your saved items stay on disk.",
        "次回は空の一時棚で起動します。保存済みの項目はそのまま残ります。",
    ),
    "restore_temporary" => (
        "Turn this on to combine your current and saved items now. Otherwise, even temporary pins expire on quit.",
        "オンにすると今の項目と保存済みの項目をまとめて保存します。オフのまま終了すると、一時棚のピン留めも消えます。",
    ),
    "temporary_shelf" => (
        "To save items before you quit, enable “Restore shelf at launch”.",
        "一時棚を残すには、終了前に設定で\n「起動時に棚を復元」をオンにします。",
    ),
    "restore_failed" => (
        "Couldn’t change the restore setting. Try again.",
        "復元の設定を変更できませんでした。もう一度お試しください。",
    ),
    "deduplicate_items" => ("Ignore duplicate items", "重複項目を追加しない"),
    "stack_multi_drop" => ("Select items dropped together", "一括追加した項目を選択"),
    "start_session" => ("Start with the session", "ログイン時に起動"),
    "edge_width" => ("Shelf activation width (px)", "棚を開く画面端の幅 (px)"),
    "shelf_opacity" => ("Shelf opacity (%)", "棚の不透明度 (%)"),
    "move_shelf" => ("Move shelf", "棚を移動"),
    "move_shelf_hint" => (
        "Drag the grip or focus it and use the arrow keys.\nRun yeet --toggle to reopen the shelf here.\nAutomatic and edge reveals use the chosen edge.",
        "取っ手をドラッグするか、Tab で選んで矢印キーで移動します。\nyeet --toggle で開くとこの位置に戻ります。\n自動表示や画面端からの呼び出しでは設定した端に出ます。",
    ),
    "reopen_saved" => (
        "Use the shortcut or yeet --toggle to reopen it at the saved position.",
        "ショートカットか yeet --toggle で、保存した位置に戻せます。",
    ),
    "position_save_failed" => (
        "Couldn’t save the shelf position.",
        "棚の位置を保存できませんでした。",
    ),
    "shelf_opacity_hint" => (
        "How opaque the shelf background is. Lower values let the window underneath show through.",
        "棚の背景の不透明度です。小さくすると下のウィンドウが透けます。",
    ),
    "screen_edge" => ("Screen edge", "表示する画面端"),
    "screen_edge_hint" => (
        "The shelf appears here during a drag. Changing the edge moves the shelf there now and clears its saved position.",
        "ドラッグ中に棚が出る側です。変更するとすぐにその端に移動し、手動で決めた位置はリセットされます。",
    ),
    "left" => ("Left", "左"),
    "right" => ("Right", "右"),
    "disabled_outputs" => ("Disabled outputs", "無効にする出力"),
    "theme" => ("Theme", "テーマ"),
    "language" => ("Language", "言語"),
    "reduced_motion" => ("Reduce motion", "動きを減らす"),
    "global_hotkey" => ("Global shortcut", "グローバルショートカット"),
    "global_hotkey_hint" => (
        "Use Ctrl, Alt, Shift, or Win plus one key",
        "Ctrl、Alt、Shift、Winのいずれかと1つのキーを指定",
    ),
    "global_hotkey_invalid" => ("Invalid shortcut", "ショートカットが無効です"),
    "global_hotkey_conflict" => (
        "This shortcut is already used or reserved.",
        "このショートカットは使用中または予約済みです。",
    ),
    "global_hotkey_restored" => (
        "The previous shortcut is still active.",
        "以前のショートカットは引き続き有効です。",
    ),
    "global_hotkey_rollback_failed" => (
        "The previous shortcut could not be restored.",
        "以前のショートカットを復元できませんでした。",
    ),
    "global_hotkey_unavailable" => (
        "Global shortcut registration is unavailable.",
        "グローバルショートカットを登録できません。",
    ),
    "apply" => ("Apply", "適用"),
    "open" => ("Open", "開く"),
    "reveal" => ("Reveal in file manager", "ファイルマネージャーで表示"),
    "reveal_saved" => ("Show saved file in folder", "保存したファイルの場所を開く"),
    "copy_file" => ("Copy file", "ファイルをコピー"),
    "copy_folder" => ("Copy folder", "フォルダーをコピー"),
    "copy_path" => ("Copy path only", "パスだけをコピー"),
    "copy_failed" => ("Couldn’t copy this item", "この項目をコピーできませんでした"),
    "copy_content" => ("Copy contents", "内容をコピー"),
    "copy_files" => ("Copy as files", "ファイルとしてコピー"),
    "copy_image" => ("Copy image", "画像をコピー"),
    "copy_text" => ("Copy text", "文章をコピー"),
    "copy_link" => ("Copy URL", "URLをコピー"),
    "copy_passages" => ("Copy text in shelf order", "上から順に文章をコピー"),
    "copy_links" => ("Copy URLs in shelf order", "上から順にURLをコピー"),
    "copy_text_links" => ("Copy text and URLs in shelf order", "上から順に文章とURLをコピー"),
    "copy_source" => ("Copy source link", "出典リンクをコピー"),
    "source_copied" => ("Source link copied", "出典をコピーしました"),
    "source_hint" => (
        "To include the source, copy its link from the preview before dragging.",
        "出典も使うときは、渡す前にプレビューからリンクをコピーできます。",
    ),
    "show_hide" => ("Show / Hide", "表示・非表示"),
    "clear" => ("Clear", "クリア"),
    "quit" => ("Quit", "終了"),
    "item_pinned" => ("{name}, pinned", "{name}、ピン留め済み"),
    "row_help" => (
        "Space or Enter opens this item or its preview. Ctrl+C copies the selection. Delete removes the selection from the shelf.",
        "Space または Enter で項目かプレビューを開きます。選択した項目を Ctrl+C でコピー、Delete で棚から外します。",
    ),
    "text_preview" => ("Text preview", "文章のプレビュー"),
    "link_preview" => ("Link preview", "リンクのプレビュー"),
    "pdf_preview" => ("First page of the PDF", "PDF の1ページ目"),
    "preview_help" => (
        "Ctrl+C copies the selected text or the item in this preview. Escape closes it.",
        "Ctrl+C で選択した文章か表示中の項目をコピーし、Esc でプレビューを閉じます。",
    ),
    "copy_to_body" => (
        "Ctrl+C copies text and original URLs from top to bottom.",
        "Ctrl+C で上から順に文章と元の URL をコピーします。",
    ),
    "copy_passage_hint" => (
        "Ctrl+C copies the text.",
        "Ctrl+C で文章をコピーします。",
    ),
    "copy_link_hint" => (
        "Ctrl+C copies the original URL.",
        "Ctrl+C で元の URL をコピーします。",
    ),
    "copy_path_hint" => (
        "Ctrl+C copies files. Text fields get their paths.",
        "Ctrl+C でファイルをコピーできます。文章にはパスが入ります。",
    ),
    "clipboard_shortcut" => ("Press {shortcut} twice", "{shortcut} を2回押す"),
    "selection_count" => ("{selected} of {total} selected", "{total}件中{selected}件を選択中"),
    "shelf_selected" => ("Selected\n{count}", "選択中\n{count}件"),
    "shelf_selected_files" => ("Selected\n{count} files", "選択中\n{count}ファイル"),
    "shelf_total" => ("Total\n{count}", "合計\n{count}件"),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_language_respects_locale_precedence_and_platform_fallback() {
        let resolve = |vars: [&str; 4], default| {
            resolve_language(vars.map(|v| (!v.is_empty()).then(|| v.to_owned())), || {
                default
            })
        };
        assert_eq!(
            resolve(["", "", "", "ja_JP.UTF-8"], false),
            Language::Japanese
        );
        assert_eq!(
            resolve(["", "en_US", "", "ja_JP.UTF-8"], false),
            Language::English
        );
        assert_eq!(
            resolve(["JA-jp", "en", "", "en"], false),
            Language::Japanese
        );
        assert_eq!(resolve(["", "", "ja:en", "en"], false), Language::Japanese);
        assert_eq!(resolve(["C", "", "", "ja_JP"], true), Language::English);
        assert_eq!(resolve([""; 4], true), Language::Japanese);
        assert_eq!(resolve([""; 4], false), Language::English);
    }

    #[test]
    fn every_ui_key_has_english_and_japanese_text() {
        let placeholders = |text: &str| {
            let mut fields = text
                .split('{')
                .skip(1)
                .map(|part| part.split_once('}').unwrap().0.to_owned())
                .collect::<Vec<_>>();
            fields.sort();
            fields
        };
        for &key in KEYS {
            let [english, japanese] = translations(key);
            assert!(!english.is_empty(), "missing English key: {key}");
            assert!(!japanese.is_empty(), "missing Japanese key: {key}");
            assert_eq!(placeholders(english), placeholders(japanese), "{key}");
        }
    }
}
