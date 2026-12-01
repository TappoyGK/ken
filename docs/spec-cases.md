# Ken 仕様例集

[正規表現仕様](spec.md)に対する受理・拒否・一致・キャプチャ・予算超過の確認例。各例はテストハーネスによって自動的に読み込まれ、規則 ID の存在・ID の一意性・件数表・Rust API と C23 FFI の実行結果が検証される。

## 分類と件数

| 分野 | ファイル | 接頭辞 | 件数 |
|---|---|---|---|
| UTF-8 契約 | [utf8.md](spec-cases/utf8.md) | `utf8` | 7 |
| エスケープと構文 | [syntax.md](spec-cases/syntax.md) | `syntax` | 10 |
| 一致・キャプチャ・反復 | [match.md](spec-cases/match.md) | `match` | 9 |
| 資源制限と予算 | [limit.md](spec-cases/limit.md) | `limit` | 2 |

## 書式

- 例は `spec-cases/` の分野別ファイルに分ける。
- 各例は `### ID 題名` で始める（`ID` は `接頭辞-3桁番号`、全ファイルを通して一意）。
- 本文に `主根拠：` に続けて `spec.md` の規則 ID をバッククォート付きの角括弧で記載する（例：`` 主根拠：`[utf8.scalar]` ``）。
- エラーになる例には `` 期待規則：`[rule.id]` `` を記載し、実際のエラーの規則 ID と完全一致で検証する。
- 入力データは次の太字ラベルと直後の `text` コードブロックで指定する（不要なラベルは省略する）。
  - `**パターン：**`：パターン文字列（ブロック内の末尾改行 1 つはブロック終端として除き、内容をそのまま UTF-8 バイト列として渡す。空パターンは空ブロックとする）。
  - `**パターン（16進数）：**`：空白と改行を除いた 2 桁 16 進バイト列をパターンとして渡す。
  - `**入力：**`：検索対象文字列（末尾改行 1 つはブロック終端として除く。改行・NUL・不正 UTF-8 を含む入力は 16 進数形式を使う）。
  - `**入力（16進数）：**`：空白と改行を除いた 2 桁 16 進バイト列を検索対象として渡す。
- `**期待結果：**` の直後に次の 4 列からなる表を置く（1 行が 1 回の検査に対応する）。

| 列 | 値 |
|---|---|
| 操作 | `validate_utf8`、`compile`、`is_match`、`full_match`、`find`、`captures`、`iter`、`group_index("name")` |
| 上限・予算 | `既定`、または `max_depth=N`・`max_insts=N`・`max_captures=N`・`max_ranges=N`・`budget=N` のカンマ区切り |
| 結果 | `Match`、`NoMatch`、`SyntaxError`、`InvalidUtf8`、`LimitExceeded`、`BudgetExceeded` |
| 値 | `find` の `Match` は `` `[begin, end)` ``、`captures` の `Match` は `` `0:[b,e) 1:[b,e) 2:none` ``、`iter` の `Match` は `` `[b,e), [b,e)` ``、`group_index` は `` `番号` `` または `` `none` ``、エラーのオフセット検証は `` `offset=N` ``、それ以外は `` `—` `` |
