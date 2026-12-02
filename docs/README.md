# 文書目録

## 仕様

| 文書 | 内容 |
|---|---|
| [正規表現仕様](spec.md) | UTF-8 契約、エスケープ、パターン文法、一致・キャプチャ規則、資源制限・予算、エラー分類 |
| [NFA 命令形式仕様](program-format.md) | 不変 `Program` のフラット構造、命令セット、文字クラス表、C の `static const` 写像 |
| [API 仕様](api.md) | Rust API および C23 FFI API、3 領域分離、アロケータ契約、所有権・寿命、診断型 |
| [仕様例集](spec-cases.md) | 受理・拒否・一致・キャプチャ・予算超過の具体例と期待結果（Rust API / C23 FFI の共通検証対象） |

## 開発・運用

| 文書 | 内容 |
|---|---|
| [開発への参加](../CONTRIBUTING.md) | イシューの書き方と更新ルール（正本：[TappoyGK/suzrin](https://github.com/TappoyGK/suzrin)） |
| [PR の作業手順](pr.md) | 作業 PR・スタック・レビュー対応の手順（正本：[TappoyGK/suzrin](https://github.com/TappoyGK/suzrin)） |
| [リリース手順](releasing.md) | リリースブランチ、ブランチ保護、CI の実行条件、成果物取得、タグと公開の手順 |
| [変更履歴](changelog.md) | バージョンごとの利用者向け変更一覧 |
| [仕様の執筆・レビュー基準](spec-writing.md) | 正本の配置・規則 ID・処理量規定の書き方（共通正本：[TappoyGK/suzrin](https://github.com/TappoyGK/suzrin)） |
| [ソースの開発規約](development.md) | 配置・命名、コメント、診断、テスト、整形・リント規約（共通正本：[TappoyGK/suzrin](https://github.com/TappoyGK/suzrin)） |

### 共有文書の更新

- `CONTRIBUTING.md`・`.github/ISSUE_TEMPLATE.md`・`.github/PULL_REQUEST_TEMPLATE.md`・`docs/pr.md` の正本は [TappoyGK/suzrin](https://github.com/TappoyGK/suzrin) にあり、変更は `suzrin` 側で行ってから `suzrin` の `scripts/sync.py` で各リポジトリへ反映する。
- `docs/spec-writing.md` と `docs/development.md` の共通部分を変更するときも、[TappoyGK/suzrin](https://github.com/TappoyGK/suzrin) の文書（`docs/spec-writing-common.md`・`docs/development-common.md`）を更新する。
