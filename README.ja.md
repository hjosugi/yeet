# Yeet

[![CI](https://github.com/hjosugi/yeet/actions/workflows/ci.yml/badge.svg)](https://github.com/hjosugi/yeet/actions/workflows/ci.yml)

Yeet は Wayland と Windows で、ファイルやフォルダー、選択した文章を一時的に預かる棚です。
棚に置いたらマウスから手を離して移動先を開き、そこへ改めてドラッグできます。
途中で Esc を押したり、受け取れない場所にドロップしたりしても、項目は棚に残ります。

![2つのファイルを保持したYeetシェルフ](docs/screenshots/yeet-linux-dark.png)

似た名前のファイルは、棚で選んで **スペースキー** を押すと中身を確認できます。
画像は **←** と **→** で棚の順に見比べられます。
同名のファイルにはフォルダー名も表示します。片方を渡したあとも、
残った行を棚から外すか Yeet を終了するまで、フォルダー名が残ります。
プレビューで **Ctrl+C** を押すと、棚で複数選んでいても表示中の1件だけをコピーします。
フォルダーに貼り付けるとファイルがコピーされ、テキストエディターに貼るとパスが入ります。
Web から画像として取り込んだ場合は画像をコピーします。
マウスや **Shift＋矢印キー** で文章を選ぶと、その部分だけをコピーします。
長い文章は先頭の 256 KiB まで表示します。選択を解除すると元のファイルや、取り込んだ文章の全文をコピーできます。
**Esc** で表示中の項目の行に戻れます。
Windows と Linux のどちらでも WebP 画像をプレビューできます。
Nix 版と AppImage 版でも、追加の画像ローダーは不要です。

棚にフォーカスがあるときに **Ctrl+V** を押すと、コピーした内容を棚に追加できます。
メッセージの本文に貼るには、棚で文章とリンクだけを選んで **Ctrl+C** を押します。
棚の上から順に、項目の間に改行が入ります。ファイルも一緒に選ぶと、
すべてファイルとしてコピーします。選択した分だけを渡すには選択中の行から、
棚全体を渡すには上部の **すべてをドラッグ** からドラッグを始めます。

GNOME Shell 拡張を使っていない場合も、棚から Firefox の入力欄に文章やリンクを
ドラッグできます。Firefox がリンク名も渡したときは、棚に名前と URL が並びます。
リンクをコピーすると、元の URL が入ります。
一部だけ引用するには、プレビューで範囲を選んで本文にドラッグします。
文章全体は棚に残ります。画像を受け取れない入力欄に落とした後も、棚を開き直して
別の場所へ渡せます。

Wayland の Firefox から棚に置いた画像は PNG のままメールに添付できます。
出典リンクがあるとファイル名の下にサイト名が表示されます。
同じ画像を出典なしで貼り付けると、別の項目として残ります。
出典を本文に貼るには、画像を右クリックして
**出典リンクをコピー** を選びます。保存や送信のときに初めて添付を読み込む
メールソフトもあります。Yeet を終了したり翌日も作業したりするなら、添付前に
画像をピン留めしておいてください。

Linux では棚からのドラッグは通常コピーで、移動するときは Shift を押しながら
ドラッグを始めます。Windows では同じドライブへのドロップは移動になり、
Ctrl を押すとコピーします。ピン留めした項目を含む場合は常にコピーします。

**原本は残しておいてください。** 棚に置いたファイルやフォルダーは、ピン留めしても
元の場所を参照します。起動中に名前や場所が変わると、移動先を確認できた場合は
棚も更新されます。ゴミ箱に入れると棚からも消え、選択は一緒に選んでいた
行だけに残ります。削除から5分以内に原本を元の場所に戻し、棚で
**Ctrl+Z** を押すとピン留めも戻ります。
選択した文章や画像を直接ドロップした場合は、内容を Yeet が保存します。

誤って棚から外したときや、Files の確認画面でコピーを取り消したときは、棚の
**戻す** を押してください。空になった棚は5秒後に隠れます。**棚に戻す** に
ポインターを置くと、表示が5秒延びます。棚が隠れても、5分以内なら画面端をクリックするか `yeet --toggle` で
開き直して **Ctrl+Z** で復元できます。重複をまとめる設定では、同じ原本を
入れ直してから **Ctrl+Z** を押すと、その行に元のピン留めが戻ります。
復元できるのは起動中の棚の項目だけです。Shift で移動したファイルは、
先に移動先のアプリで移動を取り消してください。

棚に2件以上あり、ピン留めした項目があるときは **次のピンへ** で順にたどれます。
**選択中** は選んだ件数、**ピンなしを外す** は棚全体から外す件数です。
**Tab** で選択を保ったまま行のボタンを順に移動できます。
下の操作欄に移るには **Ctrl+Tab** を押します。
ドロップ後も元のアプリにフォーカスがあるときは、棚の行をクリックしてから
**Space** でプレビューを開きます。
選択した項目だけを外すには **Delete** を押します。

**起動時に棚を復元** をオフにすると、次回は保存済みの棚を残したまま、
空の一時棚で始められます。終了前にオンに戻すと両方の項目がまとまります。
**重複項目を追加しない** がオンなら、同じ文章や出典も内容も同じ画像は
保存済みの1件にまとめ、どちらかに付けたピンを残します。
オフのまま終了すると、一時棚の項目はピン留めしたものも含めて消えます。

GNOME で棚を画面端の最前面に保つには、アプリと併せて
[GNOME Shell 拡張](docs/gnome.md#the-gnome-shell-extension)を更新してください。
各環境での確認状況は[検証表](docs/compositors.md)に記載しています。

### GNOME での動作確認

1. Files を最大化し、`yeet --toggle` で棚を開きます。Files に戻っても棚が
   画面端の手前に残ることを確認します。拡張機能を使っている場合は Yeet を
   再起動し、文字の大きさを200%にしてから100%に戻します。左右どちらに置いても
   棚と画面端の間に隙間があり、上のバーを除いた高さの中央に棚があれば成功です。
   拡張機能なしの GNOME では、画面の下端近くで棚を開き、Esc で隠してから
   同じ場所をクリックします。2回目も棚が開くことを確認します。
2. Firefox で日本語を選択し、画面端から棚へドラッグします。棚から入力欄へ
   ドラッグして、選んだ文章が一度だけ入ることを確認します。続けて入力するときは
   入力欄をクリックしてください。ウィンドウによっては棚にフォーカスが残ります。
3. 同じディスクにテスト用フォルダーを2つ用意し、棚から別の場所へドラッグします。
   通常は元が残り、Shift を押して始めると Files で移動できます。
   途中で Esc を押すと元も棚の項目も残ります。
4. テスト用ファイルを棚でピン留めし、Files で改名します。棚の表示も変わったら
   ゴミ箱へ移します。棚から消えて5分以内に Files で元に戻し、棚で **Ctrl+Z** を押すと、
   ピン留めした状態で戻ります。
5. Firefox でリンク付きの画像を棚へドラッグします。画像をピン留めし、右クリックで
   **出典リンクをコピー** してメール本文に貼り付けます。画像を添付欄にドラッグし、
   下書きを開き直して、PNG と出典の URL を確認します。送信は不要です。
6. 同じフォルダーの画像を2枚置き、1枚目と2枚目のプレビューで順に **Ctrl+C** を
   押します。テキスト欄を選んでから画面端をクリックして棚を開いた場合は、
   Esc でプレビューと棚を順に閉じ、そのまま **Ctrl+V** で2枚目のパスを貼り付けます。
   棚で2枚目を右クリックし、
   **ファイルマネージャーで表示** を選ぶと Files でその画像が選択されます。
7. 拡張機能なしの GNOME で、棚の上の取っ手をドラッグして移動し、Esc で隠します。
   Firefox のリンクをドラッグして棚が画面端に出たら、Esc で中止してボタンを離します。
   棚は再び隠れ、`yeet --toggle` で手動で決めた位置に戻ります。
8. 日本語を含む2行の文章をコピーし、棚をクリックして **Ctrl+V** で追加します。
   **Space** で開き、1行目だけを選んで Firefox の入力欄へドラッグします。
   選んだ部分が一度だけ入り、棚には2行とも残ることを確認します。
9. 棚で文章とリンクを続けて選び、**Tab** → **Shift+Tab** → **Ctrl+C** と押します。
   入力欄に貼り付けると、文章と元の URL の両方が入ります。
   ピンにマウスを合わせてもう一度コピーします。棚の上部に結果が出た直後と
   5秒後に同じ場所をクリックし、その行のピンだけが切り替わって元に戻るか確認します。

## Quick start

Nix flakesを利用できるLinuxでは、そのまま起動できます。

```sh
nix run github:hjosugi/yeet -- --hidden
```

その他のLinuxではGTK 4と`gtk4-layer-shell`を先に導入し、下記の
[release archive](#linux-へインストール)または[source build](#ソースからビルド)を
利用します。edge strip非対応環境では`yeet --toggle`を使用してください。

Windowsでは[Scoop](https://scoop.sh)で導入できます
（`scoop bucket add yeet https://github.com/hjosugi/yeet` のあと `scoop install yeet`）。
または[Releases](https://github.com/hjosugi/yeet/releases)からsetup EXEまたは
portable ZIPを取得します。起動後、既定のCtrl+Alt+Yまたは通知領域のiconを左click
して表示します。global shortcutはSettingsから変更でき、同じshortcutを素早く2回
押すとclipboardを取り込みます。開発版や未署名artifactではSmartScreenが表示される
場合があります。

## 比較

<!-- markdownlint-disable MD013 -->

| 機能 | Yeet | Yoink (macOS) | DropPoint | dragon |
| --- | --- | --- | --- | --- |
| dragを始めた時点で表示 | X11/XWaylandとWindowsで対応、既定でon | 対応 | 手動/shortcut | 非対応 |
| 画面端へのdrag中に表示 | 常駐する細いstrip | 対応 | 手動/shortcut | CLI起動 |
| Wayland native統合 | `gtk4-layer-shell`＋fallback | 対象外 | Chromium/Wayland | GTK 3、X11中心 |
| Windows対応 | 同じRust codebaseのnative backend | 非対応 | Electron版あり | 非対応 |
| 複数itemのdrag-out | 対応 | 対応 | 対応 | 対応 |
| text/image snippet | MIME typeを保持 | 対応 | 非対応 | 非対応 |
| 空になったとき自動で隠す | 対応 | 対応 | 非対応 | 終了optionあり |

<!-- markdownlint-enable MD013 -->

この表は製品の方向性を比較したもので、性能benchmarkや全環境での動作保証では
ありません。

## ドラッグ中に自動で表示

「ドラッグ中に自動で表示」は既定でonで、Yoinkと同じ挙動——画面端まで運ばなくても、
dragを始めた時点でshelfが出る——を与える設定です。従来のtriggerと排他ではありません。
Settingsでoffにしても、edge strip、global shortcut、CLIはそのまま使えます。

何を検出できるかはsessionによって変わり、Settingsのswitchがどちらであるかを示します。

<!-- markdownlint-disable MD013 -->

| session | shelfを呼び出せるdrag |
| --- | --- |
| X11、またはXWaylandが動作しているWayland | すべてのX11/XWayland drag source。XDNDが要求する`XdndSelection`の所有権移動をXFIXESで受け取ります |
| Windows | drag imageを描画するapplication全般。Explorer、browser、Officeはいずれも該当します |
| XWaylandのないWayland | なし。Wayland clientは自分のsurface外のdragを見られないため、edge stripがtriggerのままです |

<!-- markdownlint-enable MD013 -->

Yeetが知るのは「dragが存在すること」だけです。中身はshelfにdropされるまで読みません。

## 常駐時の動作

通知領域のアイコンやショートカット、ドロップ先はイベントを待ち受けます。空の棚を
隠している間、定期的なポーリングは行いません。棚から外した文章や画像は、5分間の
取り消し期限が過ぎると削除されます。ドラッグで他のアプリに渡した一時ファイルは、
最後に渡してから最長24時間保持します。Yeet を通常終了すると復元期間が終わり、
棚から外した一時ファイルも削除されます。

stripに届いたdragの検知はstrip自身が担います。stripはfile、URI list、text、image
を宣言した通常のdrop targetなので、それらを運んでいないdragはそもそも渡されず、
drag中でないpointerが横切っても何も起きません。

「ドラッグ中に自動で表示」が追加するのはhookではなくsubscriptionです。X11では
XDNDがdrag sourceに所有を要求するselection `XdndSelection` に対する
`XFixesSelectSelectionInput`、Windowsではout-of-contextの`SetWinEventHook`で
top-level windowの生成通知を受けるだけで、監視対象のapplicationにYeetのcodeは
一切載りません。どちらもdragの中身は読まず、存在しないdragを見ることもありません。

唯一通知されないのはdragの終了です。そのため、Yeetが既に反応したdragが進行中の
あいだだけ、X11 sessionは0.12秒ごとにpointer buttonが押されたままかをserverへ
問い合わせます。この問い合わせはdragとともに始まりdragとともに終わります。
drag中でなければ見るものはなく、timerも動きません。

ウィンドウの移動中は、ボタンを離しても Yeet に通知が届かないことがあります。
棚の取っ手を押すと、ボタンを離すか棚を隠すまで、0.12 秒ごとに押下状態を確認します。
ドラッグで決めた位置は、棚を動かしてボタンを離したときに保存します。
取っ手を Tab で選び、矢印キーで動かした場合は、その都度位置を保存します。

## 現在の主な機能

- file、folder、URI list、text、imageをdropできます。local pathを正規化し、browser
  由来のHTTP(S) URIは明示的なshortcutとして保持し、未対応・利用不能なURIは
  壊れたitemとして黙って追加せず報告します。
- 相手が受け取ると、渡した項目のうちピン留めしていないものが棚から外れます。
  Esc で中止したり、受け取れない場所に落としたりした場合は棚に残ります。
- 文章・URL・画像はドラッグや Ctrl+C で中身をほかのアプリに渡せます。Linux で
  文章やリンクだけを複数選んでドラッグすると、棚の順に改行でつながります。
  Files では1つのテキストファイルとして保存されます。画像やファイルを一緒に
  選ぶと、文章やリンクも含めて個別のファイルとして渡します。
- Linux StatusNotifierとWindows native notification-areaのtray menuから、表示、
  clipboard取込、clear、settings、終了を操作できます。
- Windowsのtray iconはitem数をtooltipへ表示し、左clickでshelfを切り替えます。
- Windowsのglobal shortcutは既定のCtrl+Alt+Yから変更できます。登録が競合した場合は
  Settingsへ明確なerrorを表示し、可能なら以前のshortcutを復元します。変更後も同じ
  shortcutのdouble pressでclipboardを取り込みます。
- X11、XWayland、Windows では、棚の取っ手をドラッグするか、Tab で取っ手を
  選んで矢印キーを押すと位置を決められます。
  ショートカットや `yeet --toggle` で開くとその位置に戻ります。小さい画面では
  棚が収まる場所に一時的に移ります。ドラッグ中の自動表示や画面端からの呼び出しでは、
  保存位置を保ったまま設定した端に表示されます。設定で左右を切り替えると位置をリセットできます。
- shelf背景の不透明度を設定できます。
- 「ドラッグ中に自動で表示」: どこかでdragが始まった時点でshelfが現れ、使われずに
  dragが終われば自動的に引っ込みます。既定でonで、Settingsから切り替えられます。
  edge strip、shortcut、CLIを置き換えるものではありません。
- multi-monitor strip、永続化、preview、日英UI、keyboard操作、theme、autostartを
  同じRust/GTK 4実装で提供します。

## Windows へインストール

### Scoop（推奨）

[Scoop](https://scoop.sh) はportable buildを導入し、更新も管理します。manifestは
このリポジトリの [`bucket/`](bucket) にあります。bucketとして追加してinstallします。

```powershell
scoop bucket add yeet https://github.com/hjosugi/yeet
scoop install yeet
```

以降は次のコマンドで最新releaseへ更新します。

```powershell
scoop update yeet
```

Scoopはuser profile配下へinstallし（管理者権限は不要）、`scoop uninstall yeet` で
きれいに削除できます。`%APPDATA%\hjosugi\Yeet` の設定はupdateやuninstallをまたいで
保持されます。別のbucketにも `yeet` がある場合は `scoop install yeet/yeet` で
区別します。

### installer または portable ZIP

[Releases](https://github.com/hjosugi/yeet/releases) からsetup EXEまたは
portable ZIPを取得することもできます。shelfが空のあいだYeetは背景に常駐し
（通知領域のiconと画面端の細いstrip）、Ctrl+Alt+Y・trayのclick・画面端へのdragで
呼び出すまでwindowを開きません。SmartScreenや実行時の詳細は
[Windowsの制約](docs/windows.md)を参照してください。

## Linux へインストール

### AppImage（依存なし）

AppImageはGTK 4のruntimeを同梱しているため、他に何もインストールせずに
どのディストリビューションでも動きます。

```sh
curl -fLO https://github.com/hjosugi/yeet/releases/latest/download/yeet-0.7.14-linux-x86_64.AppImage
chmod +x yeet-0.7.14-linux-x86_64.AppImage
./yeet-0.7.14-linux-x86_64.AppImage --hidden
```

### yeetup（インストール・更新・削除）

`yeetup`はプラットフォームに合ったリリースを取得し、公開チェックサムで検証し、
インストールして、書き込んだファイルを記録します。

```sh
curl -fLO https://github.com/hjosugi/yeet/releases/latest/download/yeetup-0.7.14-linux-x86_64
chmod +x yeetup-0.7.14-linux-x86_64
./yeetup-0.7.14-linux-x86_64 install      # sudo不要、~/.local へ
```

以降は`yeetup update`で最新リリースへ更新、`yeetup status`で状態確認、
`yeetup uninstall`で追加したファイルだけを正確に削除します。`--system`で
`/usr/local`へ、`--prefix DIR`で任意の場所へインストールできます。
同じバイナリをWindowsとmacOS向けにも公開しています。ただしmacOS版は素のGTK
applicationで、platform backendがまだありません。最前面固定のshelf、tray icon、
global shortcutは動作しません。

### リリースアーカイブ

現在のリリースアーカイブをダウンロードし、`/usr/local` へインストールします。

```sh
version=0.7.14
base="https://github.com/hjosugi/yeet/releases/download/v${version}"
curl -fLO "$base/yeet-${version}-linux-x86_64.tar.gz"
curl -fLO "$base/SHA256SUMS-linux.txt"
grep "yeet-${version}-linux-x86_64.tar.gz" SHA256SUMS-linux.txt | sha256sum -c -
tar -xzf "yeet-${version}-linux-x86_64.tar.gz"
root="yeet-${version}-linux-x86_64"
sudo install -Dm755 "$root/bin/yeet" /usr/local/bin/yeet
(cd "$root/share" && find . -type f \
  -exec sudo install -Dm644 '{}' "/usr/local/share/{}" \;)
yeet --hidden
```

`share`ディレクトリ全体を`cp -a`せず、1ファイルずつインストールしています。
Archなどは`/usr/local/share/man`を`/usr/share/man`へのsymlinkとして配置して
おり、再帰コピーはそのsymlinkを書き込み先として辿らず、ディレクトリで
置き換えようとして失敗するためです。

先にGTKのruntimeをインストールしてください。

```sh
# Arch Linux
sudo pacman -S gtk4 gtk4-layer-shell

# Fedora
sudo dnf install gtk4 gtk4-layer-shell

# Ubuntu 25.10以降
sudo apt install libgtk-4-1 libgtk4-layer-shell0
```

Ubuntu 24.04には`gtk4-layer-shell`パッケージがありません。Yeetを起動する前に、
CIと同じ固定バージョンをupstreamからインストールします。

```sh
sudo apt update
sudo apt install libgtk-4-dev libwayland-dev wayland-protocols meson ninja-build
git clone --depth 1 --branch v1.3.0 \
  https://github.com/wmww/gtk4-layer-shell.git /tmp/gtk4-layer-shell
meson setup /tmp/gtk4-layer-shell/build /tmp/gtk4-layer-shell \
  --prefix=/usr/local -Dexamples=false -Ddocs=false -Dtests=false \
  -Dintrospection=false -Dvapi=false
ninja -C /tmp/gtk4-layer-shell/build
sudo ninja -C /tmp/gtk4-layer-shell/build install
sudo ldconfig
```

リリースアーカイブは現在x86-64向けです。Archでは
`packaging/arch/PKGBUILD`から、Nixでは`nix run github:hjosugi/yeet`でも
インストール・起動できます。

## ソースからビルド

Rust 1.92 以上、GTK 4.10 以上、Wayland では `gtk4-layer-shell` が必要です。
Ubuntu 24.04 には GTK4 版の package がないため、CI と同じく upstream
v1.3.0 を source build してください。

PDF preview は Poppler の `pdftoppm` が利用可能なら先頭ページを表示し、
未インストールの場合は既定の PDF application で開きます。

```sh
cargo build --release
cargo test
./target/release/yeet --hidden
```

Linux では layer-shell を実行時に検出します。GNOME では専用の Shell 拡張を優先し、
使えなければ XWayland を利用します。どちらもない環境では画面端から呼び出せないため、
デスクトップのショートカットに `yeet --toggle` を登録してください。

Windows では shelf と edge strip の両方へ `HWND_TOPMOST` を適用し、shelf を
再表示するたびに topmost を再設定します。global toggle の既定値は Ctrl+Alt+Y で、
Settingsから変更できます。

これらのWindows native pathはtarget buildで型検査していますが、tray操作、shortcut
競合時のrollback、実際のfocus/display変更後も最前面を維持することは実Windows環境で
引き続き確認が必要です。確認項目は[Windows の制約](docs/windows.md)にまとめています。

CLI:

```text
yeet FILE...   ファイルを追加して表示
yeet --toggle  表示・非表示を切り替え
yeet --clear   pin されていない item を削除
yeet --hidden  非表示で起動
```

## トラブルシューティング

**起動時にconsole windowが何度も開いて閉じる（Windows）。** v0.6.0以前のYeetは
Windowsのlight/dark設定を`reg.exe`の実行で読んでおり、しかもshelfと各edge strip
のrealizeとmapのたびに実行していました。GUI subsystemのprocessから起動された
console applicationにはそれぞれ新しいconsole windowが割り当てられるため、1回の
起動で10個前後が点滅し、そのたびprocess生成のコストも払っていました。現在は
theme読み取りもautostart登録もregistry APIを直接呼ぶため、processは生成されず
consoleも出ません。`pdftoppm`を使うPDF previewだけは今もprocessを起動しますが、
`CREATE_NO_WINDOW`を付けています。

**起動しても画面に何も出ずに終わる。** GUI subsystemのprocessにはerrorを出力する
consoleがないため、起動時の失敗はlog fileへ追記します。

<!-- markdownlint-disable MD013 -->

| Platform | Log |
| --- | --- |
| Windows | `%LOCALAPPDATA%\hjosugi\Yeet\data\yeet.log` |
| Linux | `$XDG_DATA_HOME/yeet/yeet.log`（通常は `~/.local/share/yeet/yeet.log`） |
| macOS | `~/Library/Application Support/io.hjosugi.Yeet/yeet.log` |

<!-- markdownlint-enable MD013 -->

実行中の環境でのpathは`yeet --help`が表示します。Rustのpanicも、GTK自身のwarning
も同じlogに残るため、displayを開けなかったsessionもconsoleと一緒に消えるのでは
なく記録されます。logに何も残らない場合はYeet自身のcodeへ到達していません。
Windowsでは GTK runtime を読み込めなかったことを意味するので、portable ZIPから
`yeet.exe`だけを取り出すのではなく、setup EXEかScoopでinstallしてください。

**診断用の環境変数。** `YEET_BACKEND`はLinuxのshelf backend（`layer-shell`、
`x11`、`extension`、`plain`）を自動選択より優先して指定します。`YEET_DEBUG`は
global shortcutのdesktop portalとのやり取りをstderrへ出力します。どちらも
`yeet --help`に載っています。

詳細な確認項目は [Wayland compositor matrix](docs/compositors.md) と
[Windows の制約](docs/windows.md) を参照してください。README用mediaを更新する場合は
[再現可能なcapture手順](docs/demo-capture.md)に従い、未撮影項目をmockupで埋めないで
ください。
