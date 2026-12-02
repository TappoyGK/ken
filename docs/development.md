# ソースの開発規約

正規表現エンジン（Rust クレート）、C23 FFI、テストの規約を定める。仕様文書の書き方は [仕様の執筆・レビュー基準](spec-writing.md)、PR の作成・レビューは [PR の作業手順](pr.md) に従う。

Suz / Rin / Ken 共通の原則（命名・責務分離、コメントと rustdoc、ターミナル出力と診断、単体テストの配置規約、検証方針、整形・リントの方針）は [TappoyGK/suzrin の共通規約](https://github.com/TappoyGK/suzrin/blob/main/docs/development-common.md) を正本とする。以下は Ken 固有の配置・制約・検証コマンドを定める。

## 配置・命名（Ken 固有）

| 場所 | 置くもの |
|---|---|
| `ken/src/` | `ken` クレート（純粋 `#![no_std]` の `rlib`）：パターンコンパイラ・NFA 検索器・C23 FFI 実装と、内部を直接検証する単体テスト |
| `ken/tests/` | 公開 API・仕様例集・予算・ゼロ確保・C23 FFI リンクなどの統合テスト |
| `ffi/src/` | `ken-ffi` クレート（`staticlib`）：C23 FFI 静的ライブラリ `libken.a` の最終成果物クレート |
| `ffi/include/` | C23 FFI 公開ヘッダー（`ken.h`） |
| `docs/spec-cases/` | 読んで理解でき、継続して挙動を検証する Ken の仕様例 |

C23 FFI の外部シンボルには `ken_`（型は `Ken`、定数・列挙子は `KEN_`）を付ける。その他の命名・責務分離は [共通規約](https://github.com/TappoyGK/suzrin/blob/main/docs/development-common.md#命名責務) に従う。

## メモリ管理・ゼロ確保・決定性

- パターンコンパイラ・NFA 検索器・C23 FFI は `no_std`（`core` のみ）・外部クレート依存ゼロで完結させ、暗黙のシステムヒープ確保を行わない。
- 構文解析・コンパイル・検索の深さ依存パスはネイティブスタックに依存させず、反復処理または明示スタックで実装する。
- 一致結果・キャプチャ・エラー規則 ID・予算消費は Debug / Release およびプラットフォーム間で一致させる。

## コメント・診断・テスト配置

コメント・rustdoc、ターミナル出力と診断、単体テストの配置規約は [共通規約](https://github.com/TappoyGK/suzrin/blob/main/docs/development-common.md#コメントとrustdoc) に従う。なお、共通規約にある独立した「環境層」（ホスト連携は Rust API / C23 FFI で担う）および「関連診断」の仕組みは Ken には設けていない。

## 整形・リント・確認

```sh
cargo fmt --all -- --check
cargo clippy --workspace --locked --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --locked --no-deps
cargo test --workspace --locked
cargo test --workspace --locked --release
cargo build --workspace --release --locked
sh scripts/check-determinism.sh
python3 scripts/test-ci-changes.py
git diff --check
```

`cargo build --workspace --release --locked` では、`panic = "abort"` のリリース版 `libken.a` を生成できることも確認する。作業中は変更に関係するテストで確認する。上の `cargo test` は `CC` 未指定のため `PATH` 上の `clang` で動く。基準の Clang で確かめるときは、下の例のように `CC` を付ける。

### C23 テストで使う C コンパイラ

C23 の統合テスト（`ken/tests/ffi_c23.rs`・`ken/tests/c_static_roundtrip.rs`）は、Suz と同じ本家の LLVM Clang（Homebrew の `llvm@23`）で検証することを基準とする。テストは空でない環境変数 `CC` が設定されていればそのコンパイラを使用し、未設定または空の場合は `PATH` 上の `clang` を使用する。macOS では `xcrun --sdk macosx --show-sdk-path`（`DEVELOPER_DIR` に従う）で得た SDK をテスト側が `-isysroot` で明示して渡す。

```sh
CC="$(brew --prefix llvm@23)/bin/clang" cargo test --workspace --locked
```

`llvm@N` の版上げ手順は [リリース手順の CI の実行条件](releasing.md#ci-の実行条件) を参照する。
