# azooKey for Windows

[AzooKeyKanaKanjiConverter](https://github.com/azooKey/AzooKeyKanaKanjiConverter)を利用したWindows版IMEです。

> [!WARNING]
> 現在開発中であるため、安定性や機能に関しては保証できません。使用する際は自己責任でお願いします。

# インストール方法
[Releases](https://github.com/tomakura/azooKey-Windows/releases)から`azookey-setup.exe`をダウンロードし、インストーラーを実行してください。同じリリースの`azookey-setup.exe.sha256`でSHA256を確認できます。

更新後は、作業を保存してWindowsからサインアウトし、再度サインインしてください。起動中のアプリやタスクバーには旧IMEが残ることがあり、設定画面からのエンジン再起動だけではIME本体を更新できません。

# 最新の配布版: 0.1.0-alpha.15

[alpha.15のダウンロード](https://github.com/tomakura/azooKey-Windows/releases/tag/v0.1.0-alpha.15)

- 変換候補リストの余白を見直し、候補数（最大 5 件）とテキスト幅に応じて実測サイズ（`LogicalSize`）へ自動リサイズするようにしました（DPI スケーリングとのズレや候補が少ないときの下部・右側余白を解消しました）。
- 候補リストフッターのあずきアイコン左余白と設定画面のリストプレビューを調整し、表示バランスを統一しました。
- 候補 UI（`ui.exe`）をリリース時に Windows GUI サブシステム化し、不要なコマンドプロンプトが常駐する不具合を修正しました。
- 変換エンジン再起動時の `"Restart mutex poisoned"` エラー（標準出力パイプ切断時のパニック）を修正しました。
- `launcher.exe` を常駐スーパーバイザー化し、`azookey-server.exe` や `ui.exe` が異常終了した際に指数バックオフ付きで自動再起動するようにしました（設定画面からの再起動時は後継プロセスへ追従します）。
- 候補 UI（`ui.exe`）の WebView2 データ保存先を `%LOCALAPPDATA%\Azookey\WebView2` に明示指定し、`C:\Program Files\Azookey` 配下での起動失敗を修正しました。
- CUDA バックエンド用の CUDA 12.4 ランタイム DLL（`cublas64_12.dll` / `cublasLt64_12.dll` / `cudart64_12.dll`）を配布パッケージへ同梱し、CUDA 12 Toolkit 未導入環境でも動作するようにしました。

- 候補ウィンドウの「ツリー表示」モードを追加しました。「外観」設定からリスト表示と切り替えられ、文節ごとの確率・分岐候補・Zenzai（AI）補正箇所をリアルタイムに可視化できます（背景スタイル 3 種・裏変換オン／オフ対応）。
- 同梱する Zenzai モデルを `zenz-v3.2-small` へ更新し、カーソル左側の文脈を最大 128 文字、右側の文脈を最大 40 文字まで活用して同音異義語の変換精度を高めました。
- ローマ字末尾の `n` の変換時補完、起動ウォームアップと英単語索引の並列構築、Zenzai の末尾欠け・バッチ上限保護を反映しました。
- 配布先を `C:\Program Files\Azookey` へ移行し、通常権限起動・セッション別パイプ分離・UIAccess 署名に対応しました。
- 従来の入力負荷削減（確定処理の中央値 16.2ms → 0.37ms）、確定をまたぐ学習、英日混在入力、未確定文節の移動・伸縮にも対応しています。

配布物のエンジン（CUDA、推論上限 2、`zenz-v3.2-small`）では、既存 44 例が 44/44、hard 109/111、heldout 87/90、右側文脈セットが 57/60（右側なし 42/60）でした。これは小規模な自動検証の結果で、実アプリへの打鍵や描画を含みません。詳しい条件と制約は[検証記録](docs/verification.md)を参照してください。

# 機能

- [x] ライブ変換
- [x] Zenzaiを使用したニューラルかな漢字変換

- [x] 学習機能
- [x] 辞書登録機能
- [x] テーマ変更機能
- [x] 辞書のインポート/エクスポート機能
- [x] いい感じ変換
- [x] 個人最適化システム
- [x] 予測変換

チェックは機能の実装状況です。配布版の検証記録と、インストール後に必要な実入力の確認は[検証記録](docs/verification.md)を参照してください。

# 設定

スタートメニューの「Azookey 設定」、入力モード表示の歯車ボタン、またはWindows言語バーの「あ／A」を右クリックして「設定を開く」を選ぶと開けます。実行ファイルは `C:\Program Files\Azookey\azookey_settings.exe` です。

## Zenzai

同梱のモデルはzenz-v3.2-small（CC BY-SA 4.0）です。出典は[licenses/zenz.txt](licenses/zenz.txt)を参照してください。

### 変換プロファイル
設定で変換プロファイルを指定すると、プロファイルに応じた変換候補が表示されます。

### バックエンド
以下の3種類のバックエンドをサポートしています。

- **CPU**: GPUがない環境でも利用できます。GPU版より推論に時間がかかります。
- **CUDA**: NVIDIAのGPUと対応するドライバーが必要です。配布版にはバックエンドのDLLを同梱します。
- **Vulkan**: Vulkanに対応するGPUとドライバーが必要です。

バックエンドの変更後は、設定画面の「全般」から「変換エンジンを再起動」を押してください。モデル、辞書、実行ファイルが不足している場合はエラーを表示します。

CUDA/Vulkanではモデル全層をGPUへ配置し、推論バッファを変換間で再利用します。計測条件と結果は[検証記録](docs/verification.md)を参照してください。

### 個人最適化

UTF-8のテキストファイルを指定し、個人最適化を有効にすると、内容を変換プロファイルへ追加します。読み込む上限は4,096文字です。Zenzaiを有効にして使用してください。

## 学習・予測・ライブ変換

確定した候補を学習し、次回以降の変換に利用します。設定画面で学習の有効・無効と学習データの削除を操作できます。ライブ変換は初期状態でオフです。オフの間は、通常変換の要求とZenzaiの推論をSpaceなどの明示的な変換操作まで遅らせます。入力中はかなを表示し、辞書による予測候補だけを別処理で生成して候補一覧に表示します。Tabで予測候補を選び、Spaceで通常変換の候補に切り替え、Enterで確定します。ライブ変換をオンにしても、予測候補は自動で本文に挿入しません。ひらがなキーは日本語入力をオンにします。

日本語モードでも、Shift＋英字で始めた単語は確定するまで英字を保持します（例: `Windows`）。標準ローマ字入力では、辞書で判定した英単語を日本語文中でも英字で保持します（例: `kyouhagoogledekensaku` → `きょうはgoogleでけんさく` → Spaceで`今日はgoogleで検索`）。`make`のように通常のローマ字かな入力と区別しにくい綴りはかなを優先します。判定できない単語はSpaceの元の綴り候補やF10を利用できます。AZIKとカスタム入力表では自動判定を行わず、それぞれの入力表を優先します。

英日混在入力の方針は[Meltype](https://github.com/yksr-melt/Meltype)を参考にしています。本体のコードは取り込まず、SCOWLの英単語データと独自の区間判定を利用しています。辞書の出典とライセンスは[通知](server-swift/Sources/azookey-server/Resources/README.md)を参照してください。

変換中は左右キーで対象の文節を移動し、Shift＋左右で対象文節の境界を1文字ずつ伸縮できます。移動や伸縮では確定せず、Enterで確定します。未変換の入力中に左右キーを押すと、通常変換して文節の選択に入ります。変換キーは入力中にはSpaceと同じ通常変換、未入力時には日本語入力をオンにします。無変換キーは既定でカタカナ→半角カタカナ→ひらがなを順に切り替え、設定画面の「無変換キー」で英数モードへの切り替えにも変更できます。

## ユーザー辞書

読み、候補、品詞を登録し、保存すると変換エンジンへ反映されます。UTF-8のTSVまたはCSVを取り込み、TSVを書き出せます。形式は `読み<TAB>候補<TAB>品詞` または `読み,候補,品詞` です。CSVの引用符とBOMに対応します。取り込み後は「保存」を押してください。設定と辞書は `%APPDATA%\Azookey` に保存されます。

## テーマ・外観

「外観」で候補ウィンドウの表示スタイル（リスト表示 / ツリー表示）、ツリー表示の背景スタイル（透過 / 半透明パネル / カード）、入力中のリアルタイムツリー表示、背景色、アクセントカラー、文字色またはカスタムCSSを設定できます。実際の候補表示と入力モード表示には次の表示更新時に反映されます。

## いい感じ変換

外部の変換プロバイダーを指定します。実行ファイルへ `--reading <読み> --context <直前の文章>` を渡し、標準出力の各行を候補として読み込みます。実行失敗、空の出力、タイムアウトはエラーとして返します。プロバイダー自体は同梱していません。

# コミュニティ

## 開発を支援する
- [GitHub Sponsors (Miwa)](https://github.com/sponsors/ensan-hcl): 変換エンジンの開発者
- [Patreon (fkunn1326)](https://www.patreon.com/c/fkunn1326): Windowsに移植した人

## 開発に参加する

### 開発環境のセットアップ

- [Rust](https://www.rust-lang.org/tools/install)
- [PowerShell 7](https://github.com/PowerShell/PowerShell/releases) (`pwsh`をPATHへ追加)
- [Swift for Windows](https://www.swift.org/install/windows/) (Swift 6.3.2で検証)
- [protoc](https://protobuf.dev/installation/) 
- [node.js](https://nodejs.org/en/download/)
- [inno setup](https://jrsoftware.org/isinfo.php)

### ビルド

#### リポジトリのクローン
```
git clone https://github.com/fkunn1326/azookey-Windows --recursive
```
`--recursive`オプションを付けて、サブモジュールも一緒にクローンしてください。

#### cargo-makeのインストール
```
cargo install --force cargo-make
```

#### ビルド
```
cargo make build --release
```
配布版は`--release`でビルドしてください。CPU、CUDA、Vulkan用のazooKey/llama.cpp b4846 DLLをそれぞれ`llama_cpu`、`llama_cuda`、`llama_vulkan`へ配置し、CPU版の`llama.lib`を`server-swift`へ配置します。`zenz.gguf`もリポジトリ直下へ配置してください。取得元と手順は`.github/workflows/actions.yml`を参照してください。

`cargo make`のSwiftビルドでは、固定した変換器リビジョンへ`server-swift/patches`内のパッチを名前順に適用します。Swiftを直接ビルドする場合も、`swift package resolve`後に`scripts/prepare-swift-dependency.ps1`を実行してください。パッチの競合や別リビジョンを検出した場合は停止します。

`build/release`に実行ファイル、辞書、モデル、Swiftランタイムとハッシュ一覧が格納され、`build/azookey-setup.exe`が生成されます。`pwsh -ExecutionPolicy Bypass -File scripts/verify-safe.ps1`で安全な検証を実行できます。

`launcher.exe`を管理者権限なしで実行すると、変換エンジンと候補ウィンドウが起動します。リリース版の`ui.exe`はUIAccessを要求するため、インストーラーでProgram Filesへ配置して署名した後でないと起動しません。インストールせずに動かす場合はデバッグ版（`cargo make build`）を使ってください。デバッグ版の`ui.exe`はUIAccessを要求しないため、管理者として起動したアプリの上には候補を表示できません。

インストーラーは、`ui.exe`へ署名するための証明書をそのPCで作成してローカルコンピューターの「信頼されたルート証明機関」へ登録し、署名後に秘密鍵を削除します。アンインストール時に証明書も削除します。

また、IMEを登録する際は以下のように`regsvr32.exe`を使用して登録する必要があります。
```powershell
& "$env:SystemRoot\System32\regsvr32.exe" "path/to/build/release/azookey_windows.dll" /s
& "$env:SystemRoot\SysWOW64\regsvr32.exe" "path/to/build/release/x86/azookey_windows.dll" /s
```
逆に登録を解除する場合は`/u`オプションを付けて実行してください。

#### 開発時のヒント
- 開発は仮想マシンまたは専用のPCで行うことを推奨します。IMEがクラッシュするとWindowsがフリーズする可能性があります。
- IMEを解除する際、IMEを使用中のアプリケーション（メモ帳など）を終了しないと、解除できないことがあります。

# 関連

- [azooKey/azooKey](https://github.com/azooKey/azooKey): iOS / iPadOS向けの日本語キーボードアプリ
- [7ka-Hiira/fcitx5-hazkey](https://github.com/7ka-Hiira/fcitx5-hazkey): fcitx5向けのLinux版azooKey
- [azooKey/AzookeyKanakanjiConverter](https://github.com/azooKey/AzooKeyKanaKanjiConverter): azooKeyの変換エンジン

# 参考
本プロジェクトの開発にあたり、以下のリソースを参考にしました。ありがとうございます！
- [OMAMA-Taioan/khiin-rs](https://github.com/OMAMA-Taioan/khiin-rs/tree/master/windows)
- [google/mozc](https://github.com/google/mozc/tree/master/src/win32/tip)
- [microsoft/Windows-classic-samples](https://github.com/microsoft/Windows-classic-samples/tree/main/Samples/Win7Samples/winui/input/tsf/textservice)
- [dec32/ajemi](https://github.com/dec32/ajemi)
- https://zenn.dev/mkpoli/scraps/6dc57fcd0335cf
