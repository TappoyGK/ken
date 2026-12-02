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

typedef struct KenInst {
    uint8_t  op;
    uint8_t  flags;
    uint16_t aux;
    uint32_t arg;
} KenInst;

typedef struct KenRange {
    uint32_t lo;
    uint32_t hi;
} KenRange;

typedef struct KenGroupName {
    uint32_t name_offset;
    uint16_t name_len;
    uint16_t group_index;
} KenGroupName;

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

/* パターンコンパイラ */
[[nodiscard]] KenCompileLimits ken_compile_limits_default(void);

[[nodiscard]] KenStatus ken_compile(
    KenUtf8             pattern,
    KenCompileLimits    limits,
    KenBudget          *budget,
    const KenAllocator *out_alloc,
    const KenAllocator *scratch_alloc,
    KenCompiledProgram *out_prog,
    KenError           *out_err
);

void ken_compiled_program_destroy(
    KenCompiledProgram *prog,
    const KenAllocator *out_alloc
);

/* UTF-8 入力の構築 */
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
) {
    KenUtf8 u = { .bytes = bytes, .len = len };
    return u;
}

/* Program の整合性検証 */
[[nodiscard]] KenStatus ken_program_validate(
    const KenProgram *prog,
    KenError         *out_err
);

/* Workspace のサイズ計算と呼び出し側バッファでの初期化 */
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

/* 検索操作 */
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

/* 名前付きキャプチャの解決 */
[[nodiscard]] bool ken_group_index(
    const KenProgram *prog,
    const uint8_t    *name,
    size_t            name_len,
    uint16_t         *out_index
);

/* 非重複反復検索 */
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

#ifdef __cplusplus
}
#endif

#endif
