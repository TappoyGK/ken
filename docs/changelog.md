# 変更履歴

利用者に関わる変更をバージョンごとに記載し、関連する PR のリンクを付ける。イシューへのリンクは記載しない。

## v0.1.1

- 不変 `ProgramRef` を C23 の `static const` 配列と `KenProgram` 記述子へ決定的に出力する公開 API `ken::write_c_static` と `WriteCStaticError` を追加し、仕様例集の全検索・名前解決行での往復検証を整備した（[PR #11](https://github.com/TappoyGK/ken/pull/11)）。
- **Rust API の変更（`KenError` の静的 NUL 終端 UTF-8 文字列化）**：`KenError` の `rule_id`・`message` を非公開の `&'static CStr` へ統一し、`rule_id()`・`message()`・`rule_id_cstr()`・`message_cstr()`・`with_offset()` を追加した。これにより C23 FFI の `KenError.message` が Rust 側と同一の詳細メッセージをゼロ確保で返すようになった（[PR #11](https://github.com/TappoyGK/ken/pull/11)）。
- 検索が `BudgetExceeded` 等のエラーで途中打ち切りになった際に `Workspace` の世代番号が書き戻されず、同一 `Workspace` を再利用した次回検索で誤った結果が返る不具合を修正した。あわせて OOM 注入・構造上限境界・世代ラップアラウンド・`eps_stack` 連鎖・C23 FFI 異常系のテストを拡充した（[PR #13](https://github.com/TappoyGK/ken/pull/13)）。

## v0.1.0

- UTF-8 前提・線形時間 PikeVM ベースの正規表現エンジン `ken`（純粋 `#![no_std]`・外部依存ゼロ・3 領域分離・決定的予算・構造上限・名前付きキャプチャ・非重複反復検索 `Cursor`）および C23 FFI 静的ライブラリ `ken-ffi`（`libken.a`・`ffi/include/ken.h`）を初期実装した（[PR #2](https://github.com/TappoyGK/ken/pull/2)）。
- リリース手順（`docs/releasing.md`）、`main` push 時の検証済み成果物アーカイブ（`ken-macos-arm64.tar.gz`：`libken.a`・`ken.h`・`SHA256SUMS`・`COMMIT`）、および Debug / Release・macOS / Linux 間の決定性検証 CI を整備した（[PR #4](https://github.com/TappoyGK/ken/pull/4)）。
