# v0.1.0-alpha.13

`v0.1.0-alpha.12` で発生していた、候補 UI（`ui.exe`）の起動失敗により日本語入力できなくなる問題と、CUDA バックエンド起動時の `cublas64_12.dll` 不足エラーを修正した版です。

### 修正

- **候補 UI（`ui.exe`）の WebView2 データ保存先を `%LOCALAPPDATA%\Azookey\WebView2` へ変更**: `C:\Program Files\Azookey` への配置後に、WebView2 が既定で実行ファイル横（書き込み不可領域）へデータフォルダを作成しようとして失敗し、`ui.exe` が即終了して英字しか入力できなくなっていた不具合を修正しました。
- **CUDA ランタイム DLL の同梱**: 配布パッケージの `llama_cuda` に CUDA 12.4 ランタイム DLL（`cublas64_12.dll` / `cublasLt64_12.dll` / `cudart64_12.dll`）を同梱するようにしました。これにより、システムに CUDA 12 Toolkit が入っていない環境（CUDA 13 のみの環境や NVIDIA ドライバーのみの環境）でも CUDA バックエンドが動作します。
- **パッケージ検証の強化**: `scripts/verify-release.ps1` で `llama_cuda` 内の CUDA ランタイム DLL（`cublas64_*.dll` / `cublasLt64_*.dll` / `cudart64_*.dll`）の存在と x64 アーキテクチャを検証するようにしました。

### 主な機能（alpha.12 からの継続）

- **候補ウィンドウのツリー表示モード**: 「外観」設定からリスト表示とツリー表示を切り替えられ、背景スタイル 3 種（透過／半透明パネル／カード）と入力中のリアルタイムツリー表示に対応しています。
- **Zenzai `zenz-v3.2-small` と前後文脈活用**: 左文脈最大 128 文字・右文脈最大 40 文字を活用した変換に対応しています。

### インストール

`azookey-setup.exe` を実行してください。更新後は作業を保存して Windows からサインアウトし、再度サインインしてください。`azookey-setup.exe.sha256` でセットアップ EXE の SHA256 を確認できます。

### 検証範囲

Windows CI のフルビルド、`cargo clippy`、`scripts/verify-safe.ps1`、Rust・Swift・フロントエンドの自動テスト、CUDA ランタイム DLL を含む配布パッケージ照合を通過したものだけを配布します。安定版ではありません。
