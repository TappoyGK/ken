# 仕様の執筆・レビュー基準

Ken の目的は [README](../README.md) および [正規表現仕様](spec.md) を正本とする。この文書は、その規定を欠落させずに仕様を記述・整理するための基準である。

共通の原則（処理量・資源消費の定型文、正本配置の判断順、規範と例の区別、規則 ID の運用原則、編集と仕様変更の区別、機械・人による確認項目）は [TappoyGK/suzrin の共通基準](https://github.com/TappoyGK/suzrin/blob/main/docs/spec-writing-common.md) を正本とする。以下は Ken 固有の配置・規則 ID・確認事項を定める。

## 1. 処理量と資源消費の規定（Ken 固有）

Ken では [正規表現仕様](spec.md) の `[budget.cost-resources]` に従い、コンパイル上限（構文深さ・命令数・キャプチャ数・文字クラス規模）および決定的な予算（`budget`）の計上規則と、各操作の処理量・確保を明確にする。

記述の定型文（「処理量の上限を定める。」「処理量の上限を定めない。」）と 4 項目の表の書き方は [共通基準 §1](https://github.com/TappoyGK/suzrin/blob/main/docs/spec-writing-common.md#1-処理量と資源消費の規定) に従う。Ken では「外部処理」はホストから渡されたアロケータおよび出力先（`core::fmt::Write`）の処理を指す。

## 2. 正本を置く場所

| 内容 | 正本 |
|---|---|
| UTF-8 契約、エスケープ、パターン文法、一致・キャプチャ・空一致進行、予算・上限、エラー分類 | [正規表現仕様](spec.md) |
| 不変 `Program` のフラット構造、命令セット、文字クラス表、C の `static const` 配列写像 | [NFA 命令形式仕様](program-format.md) |
| Rust API・C23 FFI API・3 領域分離・アロケータ契約・所有権・診断型 | [API 仕様](api.md) |
| 受理・拒否・一致・キャプチャ・予算超過の具体例と共通テストベクタ | [仕様例集](spec-cases.md) |

配置の判断順および規範・要約・理由・例の区別は [共通基準 §2・§3](https://github.com/TappoyGK/suzrin/blob/main/docs/spec-writing-common.md#2-正本配置の判断順) に従う。

## 3. 規則 ID と参照

| 接頭辞 | 定義する文書と役割 |
|---|---|
| `utf8.`・`escape.`・`syntax.`・`class.`・`match.`・`capture.`・`budget.`・`limit.`・`error.` | [正規表現仕様](spec.md)：UTF-8、エスケープ、文法、文字クラス、一致・反復、キャプチャ、予算、上限、エラー分類 |
| `prog.` | [NFA 命令形式仕様](program-format.md)：`Program` 構造、命令セット、静的埋め込み写像 |
| `api.`・`capi.` | [API 仕様](api.md)：Rust API および C23 FFI API の契約 |

規則 ID の改名・移動・参照の扱いは [共通基準 §4](https://github.com/TappoyGK/suzrin/blob/main/docs/spec-writing-common.md#4-規則idの運用原則) に従う。

## 4. 編集と仕様変更の区別・確認

編集と仕様変更の区別、および機械・人による確認項目は [共通基準 §5・§6](https://github.com/TappoyGK/suzrin/blob/main/docs/spec-writing-common.md#5-編集と仕様変更の区別) に従う。Ken では Rust API と C23 FFI の双方が [仕様例集](spec-cases.md) の全例に対して同一の結果（一致範囲・キャプチャ・エラー規則 ID・予算消費）を返すことを機械的に検証する。
