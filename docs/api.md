# Ken API 仕様

文書の役割と編集時の判断基準は [仕様の執筆・レビュー基準](spec-writing.md) を参照すること。

この文書は、Ken の Rust API（`ken` クレート：`rlib`）および C23 FFI API（`libken.a`・`ken.h`）の契約、3 領域メモリ分離、所有権・寿命、診断型を定める。正規表現の意味と予算規則は [正規表現仕様](spec.md)、不変 `Program` の内部形式は [NFA 命令形式仕様](program-format.md) に従う。規則 ID には `api.`（共通・Rust）および `capi.`（C23 FFI 固有）を使う。

---

## 1. 共通契約

### 1.1 3 領域分離とメモリ契約

**[api.three-regions]** Ken の処理が使用するメモリ領域は、寿命と性質に応じて次の 3 つに分離する。

| 領域 | 用途 | 寿命・性質 | Suz / Rin での配置先 |
|---|---|---|---|
| **出力先（`Program` 本体）** | 不変の NFA 命令列・文字集合表・名前表 | 長寿命・読み取り専用 | Suz：`static const` 配列 / Rin：`PermArena`（凍結）または `ObjHeap` |
| **コンパイル一時領域** | 構文解析・正規化用の一時スタック・作業配列 | コンパイル完了時に一括破棄 | Suz コンパイラ一時領域 / Rin：`WorkArena` |
| **検索作業領域（`Workspace`）** | 候補状態集合・訪問印・キャプチャ作業スロット | 検索ごとに分離。準備後は追加確保なし | Suz：`arena` または固定バッファ / Rin：`WorkArena` |

**[api.allocator]** Ken は内部で暗黙にシステムヒープ（`malloc`・グローバルアロケータ等）を確保してはならない。すべての動的確保は呼び出し側が渡すアロケータまたは呼び出し側提供バッファのみを使う。個別解放（`free` / `dealloc`）が何もしない `arena` 上でも、領域の再利用や一括破棄により安全に動作する契約とする。

**[api.workspace-no-alloc]** `Workspace` の初期化が完了した後の検索操作（`is_match`・`full_match`・`find`・`captures`・`next`）は、いかなる動的メモリ確保も行ってはならない。1 つの `Workspace` は同じ `Program`（または必要サイズが収まる範囲の `Program`）に対する複数回の検索で再利用できる。

### 1.2 UTF-8 入力の 2 入口

**[api.utf8-entries]** 検索対象の受け渡しには次の 2 つの入口を設ける。

1. **検証付き入口**：任意のバイト列を `[utf8.only]` に従って検証し、予算を消費したうえで有効な UTF-8 参照を構築する。不正バイトがあれば `InvalidUtf8` を返す。
2. **検証済み入口**：有効な UTF-8 であることを言語仕様上すでに保証しているホスト（Suz・Rin 等）が、追加走査なしで UTF-8 参照を構築する。呼び出し側が有効性を保証する責任を持つ。

いずれの場合も、UTF-8 参照および検索結果が有効な間、呼び出し側は元の入力バイト列を変更・解放してはならない。

### 1.3 所有権・共有・エラー

**[api.ownership]**
- コンパイル済みの `Program` は不変であり、複数の検索・複数スレッドから同時に共有参照できる。
- `Workspace` と反復カーソルは可変状態を持つため、同時に実行する検索ごとに別インスタンスを用意する。
- 静的に埋め込んだ `Program` と、動的に確保した `Program` の所有権・破棄を明確に区別する。

**[api.error-no-alloc]** エラー型は静的文字列または固定長領域のみで構成し、エラーの生成・返却のために追加のメモリ確保を行わない。

---

## 2. Rust API（`ken` クレート）

**[api.rust-core]** `ken` クレートは外部クレート依存ゼロとし、`no_std`（`core` のみ）の `rlib` とする。`#[panic_handler]` は置かず、最終成果物側（`ken-ffi` または依存元の実行ファイル）へ委ねる。

**[api.validation]** 次の引数・組み合わせ違反に対しては、`InvalidArgument`（規則 ID `api.validation`）を返す。
- `Workspace::from_buf` に渡したバッファが `Workspace::required_align()` に整列していない、または `Workspace::required_bytes` 未満である場合
- `Workspace::from_buf` 内で必要サイズが `usize` の範囲を超える場合
- `captures` または `Cursor::next` に渡した `out_caps` の長さが `prog.capture_count` 未満である場合
- `Workspace` が初期化した命令数より大きい `ProgramRef` を検索関数へ渡した場合
- `with_captures == false` で初期化した `Workspace`、またはスロット数が不足する `Workspace` でキャプチャ付き検索を実行した場合
- `write_c_static` に `[prog.c-static]` の識別子の制約を満たさない `ident` を渡した場合

### 2.1 主要型

```rust
/// コンパイル時の構造上限（[limit.compile]）。`Default` は規定の既定上限を返す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileLimits {
    pub max_depth: u32,
    pub max_insts: u32,
    pub max_captures: u16,
    pub max_ranges: u32,
    pub max_name_len: u16,
}

impl Default for CompileLimits { /* 既定上限（[limit.compile]） */ }

/// 決定的な処理予算（[budget.model]）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub remaining: u64,
}

impl Budget {
    pub const fn new(remaining: u64) -> Self;
}

/// 入力バイト列上の UTF-8 文字境界範囲（[utf8.boundary]）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub begin: usize,
    pub end: usize,
}

/// キャプチャスロット（[capture.participation]）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capture {
    pub participated: bool,
    pub span: Span,
}

impl Capture {
    pub const fn none() -> Self;
    pub const fn some(begin: usize, end: usize) -> Self;
}

/// 結果状態とエラー（[error.kinds], [error.diagnostics]）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    SyntaxError,
    InvalidUtf8,
    LimitExceeded,
    BudgetExceeded,
    OutOfMemory,
    InvalidArgument,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KenError {
    pub kind: ErrorKind,
    pub byte_offset: Option<usize>,
    /* rule_id・message は非公開の静的 NUL 終端 UTF-8 文字列 */
}

impl KenError {
    pub const fn new(
        kind: ErrorKind,
        rule_id: &'static core::ffi::CStr,
        byte_offset: Option<usize>,
        message: &'static core::ffi::CStr,
    ) -> Self;
    pub const fn with_offset(self, byte_offset: Option<usize>) -> Self;
    pub const fn rule_id(&self) -> &'static str;
    pub const fn message(&self) -> &'static str;
    pub const fn rule_id_cstr(&self) -> &'static core::ffi::CStr;
    pub const fn message_cstr(&self) -> &'static core::ffi::CStr;
}
```

- `KenError::new` は、`rule_id` または `message` が有効な UTF-8 でない場合に panic する（`const` 文脈ではコンパイルエラーになる）。
- Ken が返す `KenError` の `rule_id` は静的 ASCII の規則 ID、`message` は静的英語文字列である（§3.1 の `KenError` と同一）。

### 2.2 アロケータと不変 `ProgramRef`

```rust
/// ホスト指定アロケータ（[api.allocator]）
pub unsafe trait Allocator {
    fn alloc(&mut self, size: usize, align: usize) -> *mut u8;
    unsafe fn dealloc(&mut self, ptr: *mut u8, size: usize, align: usize);
}

/// 不変 NFA プログラムへの借用ビュー（[prog.layout]）
#[derive(Clone, Copy, Debug)]
pub struct ProgramRef<'a> {
    pub insts: &'a [KenInst],
    pub ranges: &'a [KenRange],
    pub group_names: &'a [KenGroupName],
    pub name_bytes: &'a [u8],
    pub capture_count: u16,
}

/// アロケータの単一ブロック上に配置されたコンパイル済みプログラム
#[derive(Debug)]
pub struct CompiledProgram { /* 非公開フィールド */ }

impl CompiledProgram {
    pub fn as_ref(&self) -> ProgramRef<'_>;
    /// 確保元アロケータで単一ブロックを解放する（arena 運用時は省略可）
    pub unsafe fn destroy(self, out_alloc: &mut dyn Allocator);
}
```

- `KenInst`・`KenRange`・`KenGroupName` は、`[prog.inst]`・`[prog.class-normalized]`・`[prog.group-names]` の C 構造体と同じメモリ配置（`#[repr(C)]`）と公開フィールドを持つ Rust の型として公開する（`Clone`・`Copy`・`Debug`・`PartialEq`・`Eq` を実装する）。
- `Workspace` は内部フィールドを公開しない型であり、`Workspace::from_buf` でのみ構築できる。
- コンパイラは `out_alloc`（`Program` 本体用、単一ブロック確保）と `scratch_alloc`（コンパイル一時領域用）を別引数で受け取り、Rin の `PermArena` と `WorkArena` へ分離配置できるようにする。
- `CompiledProgram::destroy` は `out_alloc` と同じアロケータで単一ブロックを解放する。`dealloc` が無操作の `arena` で一括回収する場合は `destroy` を呼ばずに破棄してよい。
- `ProgramRef<'a>` は、静的スライス、Rin の `PermArena` 上の凍結データ、`CompiledProgram::as_ref()` のいずれからも同一の型で検索器へ渡せる。
- `Workspace::required_align() -> usize`、`Workspace::required_bytes(prog: ProgramRef<'_>, with_captures: bool) -> Option<usize>`（`prog.insts.is_empty()`・`prog.capture_count == 0`・必要サイズが `usize` を超える場合は `None`）、および `Workspace::from_buf<'a>(prog, with_captures, buf: &'a mut [u8]) -> Result<&'a mut Workspace, KenError>` により、呼び出し側が確保した作業領域上でゼロ確保検索を実行する。

### 2.3 操作一覧

```rust
// 命令コード・フラグ定数（program-format.md）
pub const KEN_OP_CHAR: u8;
pub const KEN_OP_ANY: u8;
pub const KEN_OP_CLASS: u8;
pub const KEN_OP_SPLIT: u8;
pub const KEN_OP_JUMP: u8;
pub const KEN_OP_SAVE: u8;
pub const KEN_OP_ASSERT: u8;
pub const KEN_OP_MATCH: u8;
pub const KEN_CLASS_POSITIVE: u8;
pub const KEN_CLASS_NEGATED: u8;
pub const KEN_SPLIT_NEXT_FIRST: u8;
pub const KEN_SPLIT_ALT_FIRST: u8;
pub const KEN_ASSERT_START: u8;
pub const KEN_ASSERT_END: u8;
pub const KEN_ASSERT_LINE_START: u8;
pub const KEN_ASSERT_LINE_END: u8;

pub fn validate_utf8<'a>(bytes: &'a [u8], budget: &mut Budget) -> Result<&'a str, KenError>;
pub fn validate_program(prog: ProgramRef<'_>) -> Result<(), KenError>;

pub fn compile_into(
    pattern: &str,
    limits: CompileLimits,
    budget: &mut Budget,
    out_alloc: &mut dyn Allocator,
    scratch_alloc: &mut dyn Allocator,
) -> Result<CompiledProgram, KenError>;

pub fn is_match(prog: ProgramRef<'_>, ws: &mut Workspace, input: &str, budget: &mut Budget) -> Result<bool, KenError>;
pub fn full_match(prog: ProgramRef<'_>, ws: &mut Workspace, input: &str, budget: &mut Budget) -> Result<bool, KenError>;
pub fn find(prog: ProgramRef<'_>, ws: &mut Workspace, input: &str, budget: &mut Budget) -> Result<Option<Span>, KenError>;
pub fn captures(
    prog: ProgramRef<'_>,
    ws: &mut Workspace,
    input: &str,
    budget: &mut Budget,
    out_caps: &mut [Capture],
) -> Result<bool, KenError>;

pub fn group_index(prog: ProgramRef<'_>, name: &str) -> Option<usize>;

impl<'a> Cursor<'a> {
    pub const fn new(prog: ProgramRef<'a>, input: &'a str) -> Self;
    pub fn next(&mut self, ws: &mut Workspace, budget: &mut Budget, out_caps: &mut [Capture]) -> Result<bool, KenError>;
}

/// `write_c_static` の失敗要因
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteCStaticError {
    /// 出力前の入力検証失敗（不正な `ProgramRef` または不正な C 識別子）
    InvalidInput(KenError),
    /// 出力先 `core::fmt::Write` への書き込み失敗（部分出力が残り得る）
    Fmt(core::fmt::Error),
}

pub fn write_c_static<W: core::fmt::Write + ?Sized>(
    prog: ProgramRef<'_>,
    ident: &str,
    out: &mut W,
) -> Result<(), WriteCStaticError>;
```

- 反復検索は `Cursor::new` と `Cursor::next` で提供し、`[match.iter-next]` に従う。
- `write_c_static` は `[prog.c-static]` に従い、出力前に `validate_program` および `ident` 検証を完了する。入力検証に失敗した場合は出力先へ 1 バイトも書き込まず `WriteCStaticError::InvalidInput` を返す。書き込み途中で出力先が失敗した場合は `WriteCStaticError::Fmt` を返し、出力先に部分出力が残り得る。

---

## 3. C23 FFI API（`libken.a`・`ken.h`）

**[capi.standard]** C23 FFI の静的ライブラリ `libken.a` は、`ken` クレートに依存する最終成果物クレート `ken-ffi`（`ffi/`）が `no_std` の `staticlib` として生成し、パターンコンパイラおよび NFA 検索器を C ABI として公開する。`ken-ffi` は `panic = "abort"` でビルドし、万一パニックへ到達した場合は標準エラーへ出力せず `abort()` で終了する。公開ヘッダー `ken.h` は C23（Suz ランタイムと同じ基準）に準拠し、`<stddef.h>`・`<stdint.h>` のみに依存する。公開識別子は Rin の C FFI（`rin.h`）と同じ規約とし、関数は `ken_`、型は `Ken`（UpperCamelCase）、定数・列挙子は `KEN_` で始める。

### 3.1 型定義

```c
#ifndef KEN_H
#define KEN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 命令コードおよびフラグ（docs/program-format.md） */
enum : uint8_t {
    KEN_OP_CHAR   = 0,
    KEN_OP_ANY    = 1,
    KEN_OP_CLASS  = 2,
    KEN_OP_SPLIT  = 3,
    KEN_OP_JUMP   = 4,
    KEN_OP_SAVE   = 5,
    KEN_OP_ASSERT = 6,
    KEN_OP_MATCH  = 7,
};

enum : uint8_t {
    KEN_CLASS_POSITIVE = 0,
    KEN_CLASS_NEGATED  = 1,
};

enum : uint8_t {
    KEN_SPLIT_NEXT_FIRST = 0,
    KEN_SPLIT_ALT_FIRST  = 1,
};

enum : uint8_t {
    KEN_ASSERT_START      = 0,
    KEN_ASSERT_END        = 1,
    KEN_ASSERT_LINE_START = 2,
    KEN_ASSERT_LINE_END   = 3,
};

typedef enum KenStatus : int32_t {
    KEN_STATUS_MATCH            = 0,
    KEN_STATUS_NO_MATCH         = 1,
    KEN_STATUS_SYNTAX_ERROR     = 2,
    KEN_STATUS_INVALID_UTF8     = 3,
    KEN_STATUS_LIMIT_EXCEEDED   = 4,
    KEN_STATUS_BUDGET_EXCEEDED  = 5,
    KEN_STATUS_OUT_OF_MEMORY    = 6,
    KEN_STATUS_INVALID_ARGUMENT = 7,
} KenStatus;

static_assert(sizeof(KenStatus) == 4);

typedef struct KenError {
    KenStatus   status;
    const char *rule_id;       /* NUL 終端の静的 ASCII 文字列 */
    const char *message;       /* NUL 終端の静的英語文字列 */
    bool        has_offset;
    size_t      byte_offset;
} KenError;

typedef struct KenUtf8 {
    const uint8_t *bytes;
    size_t         len;
} KenUtf8;

typedef struct KenSpan {
    size_t begin;
    size_t end;
} KenSpan;

typedef struct KenCapture {
    bool    participated;
    KenSpan span;
} KenCapture;

typedef struct KenBudget {
    uint64_t remaining;
} KenBudget;

typedef struct KenCompileLimits {
    uint32_t max_depth;
    uint32_t max_insts;
    uint16_t max_captures;
    uint32_t max_ranges;
    uint16_t max_name_len;
} KenCompileLimits;

/* Rin の RinAllocator と同じ契約：
 * - alloc != nullptr 必須。成功時は align 整列・size バイト以上の有効領域を返す。
 * - dealloc == nullptr の場合は個別解放を省略する（arena 用途）。
 * - size == 0 の要求では alloc / dealloc のいずれも呼び出さない。
 */
typedef struct KenAllocator {
    void *ctx;
    uint8_t *(*alloc)(void *ctx, size_t size, size_t align);
    void (*dealloc)(void *ctx, uint8_t *ptr, size_t size, size_t align);
} KenAllocator;

/* KenInst, KenRange, KenGroupName は program-format.md に従う */
static_assert(sizeof(KenInst) == 8);
static_assert(alignof(KenInst) == 4);
static_assert(sizeof(KenRange) == 8);
static_assert(alignof(KenRange) == 4);
static_assert(sizeof(KenGroupName) == 8);
static_assert(alignof(KenGroupName) == 4);

typedef struct KenProgram {
    const KenInst      *insts;
    uint32_t            inst_count;
    const KenRange     *ranges;
    uint32_t            range_count;
    const KenGroupName *group_names;
    uint32_t            group_name_count;
    const uint8_t      *name_bytes;
    uint32_t            name_bytes_len;
    uint16_t            capture_count;
} KenProgram;

typedef struct KenCompiledProgram {
    KenProgram program;
    uint8_t   *block;
    size_t     block_size;
    size_t     block_align;
} KenCompiledProgram;

typedef struct KenWorkspace KenWorkspace;

typedef struct KenCursor {
    const KenProgram *prog;
    KenUtf8           input;
    size_t            pos;
    bool              done;
} KenCursor;

#ifdef __cplusplus
}
#endif

#endif
```

### 3.2 関数一覧

**[capi.compile]** パターンコンパイラは次の関数を提供する。`out_alloc` は最終的な `KenProgram` 本体（単一ブロック）の確保に、`scratch_alloc` はコンパイル中の一時作業領域に使用する。`ken_compiled_program_destroy` は `out_alloc` が確保した単一ブロックを解放する（`arena` の一括回収で管理する場合は呼び出しを省略できる）。静的埋め込みの `KenProgram` は `KenCompiledProgram` とは別型であり、解放対象にしない。

```c
/* コンパイル上限の既定値（[limit.compile]） */
[[nodiscard]] KenCompileLimits ken_compile_limits_default(void);

/* パターンのコンパイル（[api.three-regions]） */
[[nodiscard]] KenStatus ken_compile(
    KenUtf8             pattern,
    KenCompileLimits    limits,
    KenBudget          *budget,
    const KenAllocator *out_alloc,
    const KenAllocator *scratch_alloc,
    KenCompiledProgram *out_prog,
    KenError           *out_err
);

/* 動的コンパイル済み Program の解放 */
void ken_compiled_program_destroy(
    KenCompiledProgram *prog,
    const KenAllocator *out_alloc
);
```

**[capi.search]** 検索器は次の関数およびリテラル構築マクロを提供する。`out_err` は `nullptr` を許容する（`nullptr` でない場合、エラー時に診断を書き込む）。`KEN_UTF8_LIT(s)` は C23 専用のマクロであり、`u8` 接頭辞付き、または接頭辞なしの文字列リテラルを NUL 終端を除外した `KenUtf8` として構築する（`u8"" s` との連結により文字列リテラル以外の引数や `u"..."`・`L"..."` 等をコンパイル時に拒否する）。空リテラル（`u8""`）および途中に NUL を含むリテラル（`u8"a\0b"`）でも正しいバイト長を返す。

```c
/* UTF-8 入力の構築（[api.utf8-entries]） */
#define KEN_UTF8_LIT(s) ((KenUtf8){ .bytes = (u8"" s), .len = sizeof(u8"" s) - 1 })

[[nodiscard]] KenStatus ken_utf8_validate(
    const uint8_t *bytes,
    size_t         len,
    KenBudget     *budget,
    KenUtf8       *out_utf8,
    KenError      *out_err
);

[[nodiscard]] static inline KenUtf8 ken_utf8_from_valid_unchecked(
    const uint8_t *bytes,
    size_t         len
);

/* Program の整合性検証（[prog.invariants]） */
[[nodiscard]] KenStatus ken_program_validate(
    const KenProgram *prog,
    KenError         *out_err
);

/* Workspace のサイズ計算と呼び出し側バッファでの初期化（[api.workspace-no-alloc]）
 * ken_workspace_size は次のいずれかに該当する場合に 0 を返す
 * （[prog.invariants] の詳細な整合性検証は ken_workspace_init が行う）：
 * - prog == nullptr
 * - inst_count == 0 または capture_count == 0
 * - 件数が 0 でないのに配列ポインタが nullptr
 * - 必要サイズが size_t を超える場合
 */
[[nodiscard]] size_t ken_workspace_size(const KenProgram *prog, bool with_captures);
[[nodiscard]] size_t ken_workspace_align(void);

[[nodiscard]] KenStatus ken_workspace_init(
    const KenProgram *prog,
    bool              with_captures,
    void             *buf,
    size_t            buf_len,
    KenWorkspace    **out_ws,
    KenError         *out_err
);

/* 検索操作（[match.operations]） */
[[nodiscard]] KenStatus ken_is_match(
    const KenProgram *prog,
    KenWorkspace     *ws,
    KenUtf8           input,
    KenBudget        *budget,
    KenError         *out_err
);

[[nodiscard]] KenStatus ken_full_match(
    const KenProgram *prog,
    KenWorkspace     *ws,
    KenUtf8           input,
    KenBudget        *budget,
    KenError         *out_err
);

[[nodiscard]] KenStatus ken_find(
    const KenProgram *prog,
    KenWorkspace     *ws,
    KenUtf8           input,
    KenBudget        *budget,
    KenSpan          *out_span,
    KenError         *out_err
);

[[nodiscard]] KenStatus ken_captures(
    const KenProgram *prog,
    KenWorkspace     *ws,
    KenUtf8           input,
    KenBudget        *budget,
    KenCapture       *out_caps,
    size_t            cap_len,
    KenError         *out_err
);

/* 名前付きキャプチャの解決（[capture.names]） */
[[nodiscard]] bool ken_group_index(
    const KenProgram *prog,
    const uint8_t    *name,
    size_t            name_len,
    uint16_t         *out_index
);

/* 非重複反復検索（[match.iter-next]） */
void ken_cursor_init(
    KenCursor        *cursor,
    const KenProgram *prog,
    KenUtf8           input
);

[[nodiscard]] KenStatus ken_cursor_next(
    KenCursor    *cursor,
    KenWorkspace *ws,
    KenBudget    *budget,
    KenCapture   *out_caps,
    size_t        cap_len,
    KenError     *out_err
);
```

### 3.3 C 側の引数検査

**[capi.validation]** C23 FFI における次の引数・組み合わせ違反に対しては、`KEN_STATUS_INVALID_ARGUMENT`（規則 ID `capi.validation`）を返す。
- 必須ポインタ引数が `nullptr` の場合
- `buf_len` が `ken_workspace_size` 未満の場合、`buf` が `ken_workspace_align()` に整列していない場合、または `Workspace` の必要サイズが `size_t` を超える場合
- `cap_len < prog->capture_count` の場合
- `with_captures == false` で初期化した `Workspace`（またはスロット数が不足する `Workspace`）を `ken_captures` やキャプチャ付き `ken_cursor_next` へ渡した場合
- `Workspace` が初期化した命令数より大きい `KenProgram` を検索関数へ渡した場合
- `KenCursor.pos` が入力バイト長を超える場合
