# Ken NFA 命令形式仕様

文書の役割と編集時の判断基準は [仕様の執筆・レビュー基準](spec-writing.md) を参照すること。

この文書は、Ken のパターンコンパイラが生成し、Rust API および C23 FFI が共通に実行する不変 NFA 命令列（`Program`）のデータ構造と命令セットの正本である。構文と一致の意味は [正規表現仕様](spec.md) に従う。規則 ID には `prog.` を使う。

---

## 1. 設計原則

**[prog.flat]** コンパイル済みパターン `Program` は、内部に生ポインタを含まない不変データとして表現する。命令間の分岐先、文字集合の参照、キャプチャ名の参照はすべて 0 始まりの配列添字（オフセット）で表す。

これにより、次の 2 つの配置方法を同一の命令形式で扱える。

- **C の静的埋め込み**：Suz コンパイラが生成 C へ `static const` 配列として出力し、実行時にコピーや初期化なしで参照する。
- **アリーナ上の凍結配置**：Rin の読み込み段階（`Builder`）で `PermArena` の連続領域へ配置し、`freeze()` 後は読み取り専用として共有する。

---

## 2. 命令セット

**[prog.inst]** すべての NFA 命令は固定幅 8 バイトの構造体で表す。

```c
typedef struct KenInst {
    uint8_t  op;     /* 命令コード */
    uint8_t  flags;  /* 命令固有フラグ（未使用時は 0） */
    uint16_t aux;    /* 補助引数（未使用時は 0） */
    uint32_t arg;    /* 主引数（未使用時は 0） */
} KenInst;
```

命令コードは次の 8 種類とする。

| `op` | 名前 | フィールドの意味 | 動作 |
|---|---|---|---|
| `0` | `KEN_OP_CHAR` | `arg` = Unicode スカラー値（`0..=0x10FFFF`、サロゲート除く） | 現在位置の 1 スカラー値が `arg` と等しければ 1 スカラー値進んで `pc + 1` へ遷移 |
| `1` | `KEN_OP_ANY` | なし | 現在位置の 1 スカラー値が LF（`U+000A`）以外であれば 1 スカラー値進んで `pc + 1` へ遷移 |
| `2` | `KEN_OP_CLASS` | `flags`: `0`=肯定 / `1`=否定、`aux`=`range_len`（1 以上）、`arg`=`range_start` | 現在位置の 1 スカラー値が `ranges[range_start .. range_start + range_len]` に含まれるか（否定なら反転）を判定し、一致すれば 1 スカラー値進んで `pc + 1` へ遷移 |
| `3` | `KEN_OP_SPLIT` | `flags`: `0`=`pc + 1` 優先 / `1`=`arg` 優先、`arg`=分岐先命令添字 | 入力を消費せず、優先順に従って高優先枝と低優先枝の 2 経路へ分岐 |
| `4` | `KEN_OP_JUMP` | `arg`=遷移先命令添字 | 入力を消費せず `arg` へ遷移 |
| `5` | `KEN_OP_SAVE` | `aux`=スロット番号（`0 .. 2 * capture_count - 1`） | 入力を消費せず、現在のバイト位置をスロット `aux` へ記録して `pc + 1` へ遷移（偶数が開始、奇数が終了） |
| `6` | `KEN_OP_ASSERT` | `flags`: `0`=`^`（入力先頭）/ `1`=`$`（入力末尾）/ `2`=`^`（行頭：`m`）/ `3`=`$`（行末：`m`） | 入力を消費せず、条件（`0`: `pos == 0`、`1`: `pos == input_len`、`2`: `pos == 0 || input[pos - 1] == 0x0A`、`3`: `pos == input_len || input[pos] == 0x0A`）を満たせば `pc + 1` へ遷移 |
| `7` | `KEN_OP_MATCH` | なし | 現在の経路を受理する |

- エントリポイントは常に命令添字 `0` とする。
- パターン全体の一致範囲（グループ `0`）の記録は、検索器側で開始・終了位置を保持するか、先頭・末尾の `SAVE 0` / `SAVE 1` により記録する。ただし `capture_count` は常に `1` 以上とし、スロット `0`・`1` をグループ `0` に割り当てる。

---

## 3. 文字集合表と名前付きキャプチャ表

**[prog.class-normalized]** 文字集合のレンジは 8 バイト構造体で表す。

```c
typedef struct KenRange {
    uint32_t lo;  /* 下限スカラー値（含む） */
    uint32_t hi;  /* 上限スカラー値（含む、lo <= hi） */
} KenRange;
```

各 `KEN_OP_CLASS` が参照する部分配列 `ranges[range_start .. range_start + range_len]` は、コンパイル時に次の正規形へ変換されていなければならない。

1. `lo <= hi` であり、`lo`・`hi` はともに有効な Unicode スカラー値である。
2. 要素は厳密な昇順かつ非重複・非隣接である（任意の隣り合う要素 `i`, `i + 1` について `ranges[i].hi + 1 < ranges[i + 1].lo`）。

これにより、検索時の文字集合判定は常に二分探索 O(log k) で決定的に実行できる。

**[prog.group-names]** 名前付きキャプチャの対応表は 8 バイト構造体の配列と UTF-8 名前バイト列で表す。

```c
typedef struct KenGroupName {
    uint32_t name_offset;  /* name_bytes 内の開始バイト位置 */
    uint16_t name_len;     /* 名前のバイト長（1..=64） */
    uint16_t group_index;  /* キャプチャグループ番号（1..=capture_count-1） */
} KenGroupName;
```

`group_names` 配列は、対応する名前バイト列の辞書順（符号なしバイト列の辞書順）で昇順にソートされていなければならない。これにより、名前からグループ番号への解決は O(log G) の二分探索で決定的に実行できる。

---

## 4. `Program` の論理構成と不変条件

**[prog.layout]** `Program` は次の 4 つの不変配列とメタデータから構成される。

| 要素 | 型 | 説明 |
|---|---|---|
| `insts` / `inst_count` | `KenInst[]` / `uint32_t` | 命令列（`1 <= inst_count <= max_insts`） |
| `ranges` / `range_count` | `KenRange[]` / `uint32_t` | 全文字集合の正規化済みレンジ列 |
| `group_names` / `group_name_count` | `KenGroupName[]` / `uint32_t` | 名前付きキャプチャ対応表（名前昇順） |
| `name_bytes` / `name_bytes_len` | `uint8_t[]` / `uint32_t` | 名前文字列の連結 UTF-8 バイト列（NUL 終端不要） |
| `capture_count` | `uint16_t` | キャプチャグループ総数（グループ `0` を含め `1` 以上） |

**[prog.invariants]** 有効な `Program` は次の不変条件をすべて満たさなければならない。

1. `inst_count >= 1` であり、すべての `SPLIT`・`JUMP` の遷移先および `CHAR`・`ANY`・`CLASS`・`SAVE`・`ASSERT` の `pc + 1` は `inst_count` 未満である。
2. すべての `KEN_OP_CLASS` の `range_start + range_len <= range_count` かつ `range_len >= 1` であり、参照先が `[prog.class-normalized]` を満たす。
3. すべての `KEN_OP_SAVE` の `aux < 2 * capture_count` である。
4. すべての `group_names` の `name_offset + name_len <= name_bytes_len`、`1 <= group_index < capture_count` であり、名前昇順かつ重複がない。

Ken のコンパイラが生成した `Program` は常にこれらを満たす。外部から構築した `Program` を受け取る API では、検証関数または実行前検査により違反を `InvalidArgument` として拒否できる。

---

## 5. C の `static const` 埋め込み写像

**[prog.c-static]** Suz コンパイラが定数パターンを生成 C へ埋め込む際は、上記 4 配列を `static const` 配列として出力し、不変の `KenProgram` 記述子から参照する。以下は `[0-9]+` を `ident = "pat0"` で `ken::write_c_static` に渡したときの実際の出力である。

```c
static const KenInst pat0_insts[] = {
    { KEN_OP_SAVE, 0, 0, 0U },
    { KEN_OP_CLASS, 0, 1, 0U },
    { KEN_OP_SPLIT, 1, 0, 1U },
    { KEN_OP_SAVE, 0, 1, 0U },
    { KEN_OP_MATCH, 0, 0, 0U },
};
static const KenRange pat0_ranges[] = {
    { 0x0030U, 0x0039U },
};
static constexpr uint16_t pat0_capture_count = 1U;
static const KenProgram pat0 = {
    .insts = pat0_insts,
    .inst_count = 5U,
    .ranges = pat0_ranges,
    .range_count = 1U,
    .group_names = nullptr,
    .group_name_count = 0U,
    .name_bytes = nullptr,
    .name_bytes_len = 0U,
    .capture_count = pat0_capture_count,
};
```

- 静的埋め込みの `KenProgram` はプログラム終了まで有効であり、実行時の確保・解放を必要としない。
- 動的にコンパイルした `Program` と静的埋め込みの `KenProgram` は、同じ命令列であればすべての検索操作で同一の結果および同一の予算消費を返さなければならない。
- `ken::write_c_static(prog, ident, out)` は、次の契約に従って決定的な C23 ソースを出力する。
  - **出力する識別子**：記述子は `static const KenProgram <ident>`、キャプチャ数定数は `static constexpr uint16_t <ident>_capture_count`、補助配列は `<ident>_insts`・`<ident>_ranges`・`<ident>_group_names`・`<ident>_name_bytes` とする。`<ident>_capture_count` は C23 の整数定数式であり、`KenCapture caps[<ident>_capture_count];` や `static_assert` にそのまま利用できる。同一翻訳単位内の他の識別子（`ken.h`・`<stddef.h>`・`<stdint.h>` が宣言する型・関数・定数・マクロを含む）との衝突回避は呼び出し側の責任とする。
  - **識別子の制約**：`ident` は空でない ASCII 文字列とし、先頭は ASCII 英字（`a-z`・`A-Z`）、2 文字目以降は ASCII 英数字または `_` のみとする。C23 のファイルスコープ予約識別子を避けるため先頭 `_` を禁止し、補助配列名 `<ident>_insts` 等で `__` を含む名前が生成されるのを防ぐため末尾 `_` および途中の連続アンダースコア `__` も禁止する。また、C23 のキーワードも禁止する。
  - **空の表の扱い**：C23 は長さ 0 の配列を認めないため、要素数 0 の表（`ranges`・`group_names`・`name_bytes`）は配列定義を出力せず、`KenProgram` 構造体のポインタに `nullptr`、件数に `0U` を設定する。
  - **決定性**：同じ `ProgramRef` と `ident` に対する出力は、実行環境・ビルド設定に依存せず常にバイト単位で一致する。
