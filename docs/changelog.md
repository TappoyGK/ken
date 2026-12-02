# 変更履歴

利用者に関わる変更をバージョンごとに記載し、関連する PR のリンクを付ける。イシューへのリンクは記載しない。

## v0.2.0

- スコープ付きインラインフラグ付き非キャプチャグループ `(?i:...)`・`(?m:...)`・`(?im:...)`・`(?mi:...)` を追加し、ASCII 大文字・小文字無視（`i`：ASCII 英字限定・ロケール非依存・文字集合および名前付きクラス展開対応）と複数行アンカー（`m`：LF 区切りの行頭・行末一致、`KEN_ASSERT_LINE_START`・`KEN_ASSERT_LINE_END`）をサポートした（[PR #22](https://github.com/TappoyGK/ken/pull/22)）。

## v0.1.2

- C23 FFI ヘッダ（`ffi/include/ken.h`）および `ken::write_c_static` を C23 機能で厳格化した。`KenStatus` の固定基底型 `int32_t`（Rust `#[repr(i32)]`）化、意味ごとに分離した `enum : uint8_t` 定数への置換（`#define` 廃止）、全非 `void` 公開関数への `[[nodiscard]]` 付与、`KenInst`・`KenRange`・`KenGroupName` のレイアウト `static_assert`、C23 専用リテラル構築マクロ `KEN_UTF8_LIT`、`write_c_static` の空表 `nullptr` 化および `static constexpr uint16_t <ident>_capture_count` 出力を追加した（[PR #17](https://github.com/TappoyGK/ken/pull/17)）。
- 外部依存なしの PikeVM ベンチマーク（`cargo bench --locked -p ken`）を常設し、予算消費および決定性を完全に維持したまま検索器のホットパスを最適化した（`is_match` / `full_match` 専用経路 `exec_match_bool`、`WANT_CAPTURES` 特化、ε 閉包の末尾遷移化、4 レンジ以下の線形スキャン短絡により 1.05〜2.16 倍高速化）（[PR #19](https://github.com/TappoyGK/ken/pull/19)）。
- C23 統合テストが環境変数 `CC` を優先し、macOS では `xcrun --sdk macosx --show-sdk-path` の SDK を `-isysroot` で明示するよう変更した。あわせて CI（`macos-26`）の C コンパイラを Suz と同じ Homebrew の本家 LLVM Clang（`llvm@23`）へ統一した（[PR #20](https://github.com/TappoyGK/ken/pull/20)）。

## v0.1.1

- 不変 `ProgramRef` を C23 の `static const` 配列と `KenProgram` 記述子へ決定的に出力する公開 API `ken::write_c_static` と `WriteCStaticError` を追加し、仕様例集の全検索・名前解決行での往復検証を整備した（[PR #11](https://github.com/TappoyGK/ken/pull/11)）。
- **Rust API の変更（`KenError` の静的 NUL 終端 UTF-8 文字列化）**：`KenError` の `rule_id`・`message` を非公開の `&'static CStr` へ統一し、`rule_id()`・`message()`・`rule_id_cstr()`・`message_cstr()`・`with_offset()` を追加した。これにより C23 FFI の `KenError.message` が Rust 側と同一の詳細メッセージをゼロ確保で返すようになった（[PR #11](https://github.com/TappoyGK/ken/pull/11)）。
- 検索が `BudgetExceeded` 等のエラーで途中打ち切りになった際に `Workspace` の世代番号が書き戻されず、同一 `Workspace` を再利用した次回検索で誤った結果が返る不具合を修正した。あわせて OOM 注入・構造上限境界・世代ラップアラウンド・`eps_stack` 連鎖・C23 FFI 異常系のテストを拡充した（[PR #13](https://github.com/TappoyGK/ken/pull/13)）。

## v0.1.0

- UTF-8 前提・線形時間 PikeVM ベースの正規表現エンジン `ken`（純粋 `#![no_std]`・外部依存ゼロ・3 領域分離・決定的予算・構造上限・名前付きキャプチャ・非重複反復検索 `Cursor`）および C23 FFI 静的ライブラリ `ken-ffi`（`libken.a`・`ffi/include/ken.h`）を初期実装した（[PR #2](https://github.com/TappoyGK/ken/pull/2)）。
- リリース手順（`docs/releasing.md`）、`main` push 時の検証済み成果物アーカイブ（`ken-macos-arm64.tar.gz`：`libken.a`・`ken.h`・`SHA256SUMS`・`COMMIT`）、および Debug / Release・macOS / Linux 間の決定性検証 CI を整備した（[PR #4](https://github.com/TappoyGK/ken/pull/4)）。
