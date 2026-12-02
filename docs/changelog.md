# 変更履歴

利用者に関わる変更をバージョンごとに記載し、関連する PR のリンクを付ける。イシューへのリンクは記載しない。

## v0.1.0

- UTF-8 前提・線形時間 PikeVM ベースの正規表現エンジン `ken`（純粋 `#![no_std]`・外部依存ゼロ・3 領域分離・決定的予算・構造上限・名前付きキャプチャ・非重複反復検索 `Cursor`）および C23 FFI 静的ライブラリ `ken-ffi`（`libken.a`・`ffi/include/ken.h`）を初期実装した（[PR #2](https://github.com/TappoyGK/ken/pull/2)）。
- リリース手順（`docs/releasing.md`）、`main` push 時の検証済み成果物アーカイブ（`ken-macos-arm64.tar.gz`：`libken.a`・`ken.h`・`SHA256SUMS`・`COMMIT`）、および Debug / Release・macOS / Linux 間の決定性検証 CI を整備した（[PR #4](https://github.com/TappoyGK/ken/pull/4)）。
