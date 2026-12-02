# リリース手順

作業 PR は `release/vVERSION` に集める。リリースブランチから `main` へのドラフト PR を早期に作り、作業 PR の取り込みに合わせて更新する。最後のリリース準備 PR でバージョンと変更履歴を確定する。GitHub Release の公開には、マージ後の `main` のコミットから CI で生成・検証した静的ライブラリ（`libken.a`）と C23 ヘッダ（`ffi/include/ken.h`）のアーカイブを使う。PR の区分は [PR の種類](pr.md#prの種類) を参照する。

## 毎回の進め方

1. 最新の `main` から `release/vVERSION` を作り、push する。
2. `main` との差分ができた時点で、`main` 向けのリリース PR をドラフトとして作る。差分がない間は作成できないため、最初の作業 PR を取り込んだ直後に作成する。
3. [PR の作業手順](pr.md) に従って作業 PR を取り込む。
4. 公開対象が揃ったら、スタックの最後のリリース準備 PR でバージョンと変更履歴を確定する。取り込む全作業 PR と変更履歴を照合し、利用者向けの変更が欠けていないことを確認する。
5. 準備 PR を取り込んだら、リリース PR のタイトル・説明・関連イシュー（`Closes #番号`）を確定し、ドラフトを解除する。人間がレビューと CI の結果確認を行い、merge commit で `main` へ取り込む。
6. マージ後の `main` のコミットに対応する検証済み成果物を取得・確認する。
7. タグと GitHub Release を公開し、取り込み済みのリリースブランチを削除する。

## 1. リリースブランチの作成

最新の `main` から `release/vVERSION` を作成して push する。1 つのリリースブランチに、複数の作業 PR を取り込める。

`main` との差分ができたら、次のコマンドでドラフトのリリース PR を作成する。説明は実際の改行を持つファイルに用意する。既存のリリース PR がある場合は、それを更新する。

```sh
gh pr create --base main --head release/vVERSION --draft \
    --title "release: vVERSION" --body-file /path/to/release-pr.md
```

### ブランチ保護

`main` のみを保護対象とし、リリース PR 経由でのみ変更する。最新の `main` を反映した `checks` および `determinism-platforms` の成功を必須とし、force push とブランチ削除を禁止する。

`release/*` は保護しない。リリース PR を `main` へ取り込んで公開した後に、そのリリースブランチを削除するためである。

## 2. 作業 PR の取り込み

作業 PR の作成・レビュー・スタック管理は [PR の作業手順](pr.md) に従う。

## 3. リリース準備とリリース PR

### バージョンと変更履歴

リリース準備 PR は、そのリリースで `release/*` に最後に取り込む PR とする。公開対象の作業 PR を取り込んだ後、リリース準備用のブランチでバージョンと変更履歴を確定する。[作業 PR のスタック](pr.md#作業prのスタック) の最後に積み、準備 PR の後に変更が追加された場合は、その上に載せ直して内容を更新する。

コミット・レビュー・マージは [コミットとレビュー対応](pr.md#コミットとレビュー対応) に従う。CI の設定は [ワークフロー](../.github/workflows/ci.yml) を参照する。

1. `ken/Cargo.toml` と `ffi/Cargo.toml` の `version` を `VERSION` に更新する（`Cargo.lock` も同期する）。変更履歴および公開するタグと一致させる。
2. [変更履歴](changelog.md) に `## vVERSION` を確定し、取り込む全作業 PR の利用者向けの変更と PR リンク（`（[PR #番号](...)）`）が漏れていないか照合する。変更履歴にはイシューへのリンクを記載しない。

### 全体の検査とレビュー

作成済みの `main` 向けリリース PR は、準備中はドラフトを維持し、作業 PR をリリースブランチへ取り込むことで差分を更新する。最後の準備 PR を取り込んだ後、説明を確定した公開内容に書き直し、関連イシューの `Closes #番号` を揃えてドラフトを解除する。古い取り込み順や準備中の記述を残さない。イシューのクローズは、リリース PR の `Closes #番号` で行う。

人間が差分と変更後の全体をレビューする。最新の `main` をリリースブランチへ取り込む必要がある場合も、取り込み用の作業 PR を使う。CI の成功を確認した状態で、人間がリリース PR をマージする。作業 PR 単位のコミットを保つため、リリース PR には merge commit を使う。修正が必要な場合は、リリースブランチ向けの作業 PR を追加する。

### CI の実行条件

テストの規模が小さいため、すべての場面で同じジョブ（`checks`・`determinism-linux`・`determinism-platforms`）を実行する。

| 場面 | ジョブ | 内容 |
|---|---|---|
| 作業 PR → `release/*` | `checks`・`determinism-linux`・`determinism-platforms` | 書式・Clippy・`rustdoc`・debug / release テスト・release ビルドと成果物確認・Debug / Release 決定性比較・macOS / Linux 決定性比較 |
| `release/*` への push | `checks`・`determinism-linux`・`determinism-platforms` | 同上 |
| リリース PR → `main` | `checks`・`determinism-linux`・`determinism-platforms` | 同上。`main` の保護で `checks` と `determinism-platforms` の成功を必須にする |
| `main` への push | `checks`・`determinism-linux`・`determinism-platforms` | 同上。検証した成果物のアーカイブ（`ken-macos-arm64.tar.gz`）を Actions に保存する（下の条件で検査を省く場合は保存しない） |
| 手動実行 | `checks`・`determinism-linux`・`determinism-platforms` | 同上。変更の分類による省略をしない（成果物の保存は行わない） |

`changes` ジョブが変更を分類し（`scripts/test-ci-changes.py` で判定を検証した上で `scripts/ci-changes.py` を実行）、仕様書（`docs/spec.md`・`docs/program-format.md`・`docs/api.md`）と仕様例集（`docs/spec-cases.md`・`docs/spec-cases/`）以外の `.md` だけの変更、または変更したファイルがない場合は、これらのジョブ（および `main` への push での成果物の保存）を省く。手動実行・新規ブランチ作成・比較元のコミットを取得できない push では、この省略を行わない。判定の実装は [判定スクリプト](../scripts/ci-changes.py) を参照する。

`checks` ジョブ（macOS）の C23 テストは、Homebrew の本家 LLVM Clang（`llvm@23`）を `CC` で指定して実行し、SDK は `xcrun --sdk macosx --show-sdk-path`（`DEVELOPER_DIR` に従う）で得たパスを `-isysroot` で明示して渡す。`rustc` の内蔵 LLVM のメジャー版を上げるときは、`.github/workflows/ci.yml` の `llvm@N` およびバージョン検査・`docs/development.md` の例・この節を同じ PR でそろえる（関連：`TappoyGK/suz#306`）。Linux の `determinism-linux` ジョブは C23 テストを実行しない。

## 4. `main` の再検査と成果物の取得

マージによる `main` への push で、CI（`checks`・`determinism-linux`・`determinism-platforms`）が再実行される。失敗した場合は公開を止め、修正を別の PR で行う。マージ済みのコミットが CI の失敗によって自動で取り消されることはない。[CI の実行条件](#ci-の実行条件) で検査を省いた `main` のコミットには成果物がないので、公開の対象にできない。

公開対象のコミットと一致する、成功した `main` の CI 実行を選ぶ。Actions の成果物 `ken-macos-arm64-COMMIT` をダウンロードし、中の `ken-macos-arm64.tar.gz` を展開する。

| ファイル | 内容 |
|---|---|
| `libken.a` | 検証済みの C23 FFI 静的ライブラリ |
| `ken.h` | 検証済みの C23 公開ヘッダ（`ffi/include/ken.h`） |
| `SHA256SUMS` | `libken.a` と `ken.h` の SHA-256 |
| `COMMIT` | ビルド元のコミット ID |

展開したディレクトリで次を実行し、ハッシュとコミット ID を確認する。

```sh
shasum -a 256 -c SHA256SUMS
cat COMMIT
```

成果物の保存期間は 30 日とする。成果物は 30 日以内に取得する。期限を過ぎた成果物は作り直せない。

## 5. タグと公開

検査に成功した `main` 上の公開対象コミットに `vVERSION` のタグを付け、push する。タグの参照先と成果物の `COMMIT` が一致することを確認する。

```sh
git tag -a vVERSION -m "release: vVERSION"
git push origin vVERSION
```

そのタグから GitHub Release を作成し、対象 OS・CPU（macOS arm64）を明示する。4. で取得・確認した `ken-macos-arm64.tar.gz` を添付し、その SHA-256、変更内容、検証環境を記したリリースノートを公開する。

公開が完了したら、取り込み済みのリリースブランチを削除する。

```sh
git push origin --delete release/vVERSION
```

## ローカルでの検査

リポジトリのルートで次を実行し、すべて警告・失敗なしで通ることを確認する。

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

公開用の静的ライブラリ（`target/release/libken.a`）と C23 ヘッダ（`ffi/include/ken.h`）が揃っていることも確認する。
