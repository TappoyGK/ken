//! C23 FFI（`ffi/include/ken.h` と `libken.a`）のリンクおよび動作検証テスト。

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn c_compiler() -> OsString {
    match std::env::var_os("CC") {
        Some(cc) if !cc.is_empty() => cc,
        _ => OsString::from("clang"),
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

const C23_TEST_SRC: &str = r#"
#include "ken.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

typedef struct CountAlloc {
    size_t alloc_calls;
    size_t dealloc_calls;
} CountAlloc;

static uint8_t *count_alloc(void *ctx, size_t size, size_t align) {
    CountAlloc *c = (CountAlloc *)ctx;
    c->alloc_calls += 1;
    size_t a = align < sizeof(void *) ? sizeof(void *) : align;
    void *ptr = nullptr;
    if (posix_memalign(&ptr, a, size) != 0) {
        return nullptr;
    }
    return (uint8_t *)ptr;
}

static void count_dealloc(void *ctx, uint8_t *ptr, size_t size, size_t align) {
    (void)size;
    (void)align;
    CountAlloc *c = (CountAlloc *)ctx;
    c->dealloc_calls += 1;
    free(ptr);
}

/* 静的埋め込み KenProgram: [0-9]+ */
static const KenInst pat_digits_insts[] = {
    { KEN_OP_SAVE,  0, 0, 0 },
    { KEN_OP_CLASS, KEN_CLASS_POSITIVE, 1, 0 },
    { KEN_OP_SPLIT, KEN_SPLIT_ALT_FIRST, 0, 1 },
    { KEN_OP_SAVE,  0, 1, 0 },
    { KEN_OP_MATCH, 0, 0, 0 },
};

static const KenRange pat_digits_ranges[] = {
    { 0x0030, 0x0039 },
};

static const KenProgram pat_digits = {
    .insts            = pat_digits_insts,
    .inst_count       = 5,
    .ranges           = pat_digits_ranges,
    .range_count      = 1,
    .group_names      = nullptr,
    .group_name_count = 0,
    .name_bytes       = nullptr,
    .name_bytes_len   = 0,
    .capture_count    = 1,
};

int main(void) {
    KenError err = {0};

    /* 1. 静的埋め込み KenProgram の検証と検索 */
    assert(ken_program_validate(&pat_digits, &err) == KEN_STATUS_MATCH);

    size_t ws_size = ken_workspace_size(&pat_digits, false);
    size_t ws_align = ken_workspace_align();
    assert(ws_size > 0 && ws_align > 0);
    void *ws_buf = nullptr;
    assert(posix_memalign(&ws_buf, ws_align < sizeof(void *) ? sizeof(void *) : ws_align, ws_size) == 0);

    KenWorkspace *ws = nullptr;
    assert(ken_workspace_init(&pat_digits, false, ws_buf, ws_size, &ws, &err) == KEN_STATUS_MATCH);

    const char *sample = "kick_042.wav";
    KenUtf8 input = ken_utf8_from_valid_unchecked((const uint8_t *)sample, strlen(sample));
    KenBudget budget = { .remaining = 100000 };
    KenSpan span = {0};
    assert(ken_find(&pat_digits, ws, input, &budget, &span, &err) == KEN_STATUS_MATCH);
    assert(span.begin == 5 && span.end == 8);
    free(ws_buf);

    /* 2. 動的コンパイル + 名前付きキャプチャ + 検索中ゼロ確保 */
    CountAlloc out_cnt = {0};
    CountAlloc scratch_cnt = {0};
    KenAllocator out_alloc = { .ctx = &out_cnt, .alloc = count_alloc, .dealloc = count_dealloc };
    KenAllocator scratch_alloc = { .ctx = &scratch_cnt, .alloc = count_alloc, .dealloc = count_dealloc };

    const char *pat_s = "^(?<key>[a-z_]+)[ \t]*=[ \t]*(?<value>[0-9]+)$";
    KenUtf8 pat_u = ken_utf8_from_valid_unchecked((const uint8_t *)pat_s, strlen(pat_s));
    KenCompiledProgram compiled = {0};
    KenBudget cbudget = { .remaining = 100000 };
    assert(ken_compile(
        pat_u,
        ken_compile_limits_default(),
        &cbudget,
        &out_alloc,
        &scratch_alloc,
        &compiled,
        &err
    ) == KEN_STATUS_MATCH);
    assert(out_cnt.alloc_calls == 1);
    assert(scratch_cnt.alloc_calls == scratch_cnt.dealloc_calls);

    uint16_t key_idx = 0, val_idx = 0;
    assert(ken_group_index(&compiled.program, (const uint8_t *)"key", 3, &key_idx));
    assert(ken_group_index(&compiled.program, (const uint8_t *)"value", 5, &val_idx));
    assert(key_idx == 1 && val_idx == 2);

    size_t cws_size = ken_workspace_size(&compiled.program, true);
    void *cws_buf = nullptr;
    assert(posix_memalign(&cws_buf, ws_align < sizeof(void *) ? sizeof(void *) : ws_align, cws_size) == 0);
    KenWorkspace *cws = nullptr;
    assert(ken_workspace_init(&compiled.program, true, cws_buf, cws_size, &cws, &err) == KEN_STATUS_MATCH);

    const char *line = "volume = 75";
    KenUtf8 line_u = {0};
    KenBudget sbudget = { .remaining = 100000 };
    assert(ken_utf8_validate((const uint8_t *)line, strlen(line), &sbudget, &line_u, &err) == KEN_STATUS_MATCH);

    size_t before_allocs = out_cnt.alloc_calls + scratch_cnt.alloc_calls;
    KenCapture caps[3] = {0};
    assert(ken_captures(&compiled.program, cws, line_u, &sbudget, caps, 3, &err) == KEN_STATUS_MATCH);
    assert(out_cnt.alloc_calls + scratch_cnt.alloc_calls == before_allocs);
    assert(caps[1].participated && caps[1].span.begin == 0 && caps[1].span.end == 6);
    assert(caps[2].participated && caps[2].span.begin == 9 && caps[2].span.end == 11);

    /* 3. 不正 UTF-8 拒否 */
    const uint8_t bad_utf8[2] = { 0xC0, 0xAF };
    KenUtf8 bad_out = {0};
    KenBudget ubudget = { .remaining = 100 };
    assert(ken_utf8_validate(bad_utf8, 2, &ubudget, &bad_out, &err) == KEN_STATUS_INVALID_UTF8);
    assert(strcmp(err.rule_id, "utf8.only") == 0);
    assert(err.has_offset && err.byte_offset == 0);

    /* 4. 不正な KenProgram および初期化後の書き換えでもパニックせず INVALID_ARGUMENT を返す */
    KenInst mut_insts[2] = {
        { KEN_OP_CLASS, KEN_CLASS_POSITIVE, 1, 0 },
        { KEN_OP_MATCH, 0, 0, 0 },
    };
    KenRange mut_rg[1] = { { 'a', 'a' } };
    KenProgram mut_prog = {
        .insts            = mut_insts,
        .inst_count       = 2,
        .ranges           = mut_rg,
        .range_count      = 1,
        .group_names      = nullptr,
        .group_name_count = 0,
        .name_bytes       = nullptr,
        .name_bytes_len   = 0,
        .capture_count    = 1,
    };
    size_t mws_size = ken_workspace_size(&mut_prog, false);
    void *mws_buf = nullptr;
    assert(posix_memalign(&mws_buf, ws_align < sizeof(void *) ? sizeof(void *) : ws_align, mws_size) == 0);
    KenWorkspace *mws = nullptr;
    assert(ken_workspace_init(&mut_prog, false, mws_buf, mws_size, &mws, &err) == KEN_STATUS_MATCH);

    KenUtf8 a_u = ken_utf8_from_valid_unchecked((const uint8_t *)"a", 1);
    KenBudget bbudget = { .remaining = 1000 };
    mut_insts[0].aux = 50; /* range_len を範囲外へ書き換え */
    assert(ken_program_validate(&mut_prog, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_is_match(&mut_prog, mws, a_u, &bbudget, &err) == KEN_STATUS_INVALID_ARGUMENT);

    mut_insts[0].op = KEN_OP_JUMP;
    mut_insts[0].aux = 0;
    mut_insts[0].arg = 1000; /* 範囲外 JUMP へ書き換え */
    assert(ken_is_match(&mut_prog, mws, a_u, &bbudget, &err) == KEN_STATUS_INVALID_ARGUMENT);
    free(mws_buf);

    /* 5. ken_cursor_next で cap_len < capture_count は INVALID_ARGUMENT を返す */
    const char *cap_pat = "(a+)(b)?";
    KenUtf8 cap_pat_u = ken_utf8_from_valid_unchecked((const uint8_t *)cap_pat, strlen(cap_pat));
    KenCompiledProgram cap_compiled = {0};
    KenBudget cp_budget = { .remaining = 100000 };
    assert(ken_compile(
        cap_pat_u,
        ken_compile_limits_default(),
        &cp_budget,
        &out_alloc,
        &scratch_alloc,
        &cap_compiled,
        &err
    ) == KEN_STATUS_MATCH);
    assert(cap_compiled.program.capture_count == 3);

    size_t iws_size = ken_workspace_size(&cap_compiled.program, true);
    void *iws_buf = nullptr;
    assert(posix_memalign(&iws_buf, ws_align < sizeof(void *) ? sizeof(void *) : ws_align, iws_size) == 0);
    KenWorkspace *iws = nullptr;
    assert(ken_workspace_init(&cap_compiled.program, true, iws_buf, iws_size, &iws, &err) == KEN_STATUS_MATCH);

    const char *iter_in = "ab ab";
    KenUtf8 iter_u = ken_utf8_from_valid_unchecked((const uint8_t *)iter_in, strlen(iter_in));
    KenCursor cursor = {0};
    ken_cursor_init(&cursor, &cap_compiled.program, iter_u);
    KenCapture small_caps[1] = {0};
    KenBudget ibudget = { .remaining = 100000 };
    assert(ken_cursor_next(&cursor, iws, &ibudget, small_caps, 1, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);

    /* with_captures == false の Workspace を ken_captures へ渡した場合も capi.validation を返す */
    size_t nocap_size = ken_workspace_size(&cap_compiled.program, false);
    void *nocap_buf = nullptr;
    assert(posix_memalign(&nocap_buf, ws_align < sizeof(void *) ? sizeof(void *) : ws_align, nocap_size) == 0);
    KenWorkspace *nocap_ws = nullptr;
    assert(ken_workspace_init(&cap_compiled.program, false, nocap_buf, nocap_size, &nocap_ws, &err) == KEN_STATUS_MATCH);
    KenCapture full_caps[3] = {0};
    assert(ken_captures(&cap_compiled.program, nocap_ws, iter_u, &ibudget, full_caps, 3, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);
    free(nocap_buf);

    assert(ken_cursor_next(&cursor, iws, &ibudget, full_caps, 3, &err) == KEN_STATUS_MATCH);
    assert(full_caps[0].span.begin == 0 && full_caps[0].span.end == 2);
    assert(ken_cursor_next(&cursor, iws, &ibudget, full_caps, 3, &err) == KEN_STATUS_MATCH);
    assert(full_caps[0].span.begin == 3 && full_caps[0].span.end == 5);
    assert(ken_cursor_next(&cursor, iws, &ibudget, full_caps, 3, &err) == KEN_STATUS_NO_MATCH);

    free(iws_buf);
    ken_compiled_program_destroy(&cap_compiled, &out_alloc);

    free(cws_buf);
    ken_compiled_program_destroy(&compiled, &out_alloc);
    assert(out_cnt.dealloc_calls == 2);

    /* 6. C23 固有機能: enum : uint8_t 固定幅・KEN_UTF8_LIT（UTF-8 / 空 / 途中 NUL）・空初期化 {} */
    static_assert(sizeof(KEN_OP_CHAR) == 1);
    static_assert(sizeof(KEN_CLASS_NEGATED) == 1);
    static_assert(sizeof(KEN_SPLIT_ALT_FIRST) == 1);
    static_assert(sizeof(KEN_ASSERT_END) == 1);
    static_assert(sizeof(KenStatus) == 4);

    KenUtf8 utf8_jp = KEN_UTF8_LIT(u8"日本語");
    assert(utf8_jp.len == 9);
    KenUtf8 utf8_empty = KEN_UTF8_LIT(u8"");
    assert(utf8_empty.len == 0);
    KenUtf8 utf8_nul = KEN_UTF8_LIT(u8"a\0b");
    assert(utf8_nul.len == 3 && utf8_nul.bytes[0] == 'a' && utf8_nul.bytes[1] == 0 && utf8_nul.bytes[2] == 'b');

    KenCompiledProgram nul_compiled = {};
    KenBudget nul_budget = { .remaining = 100000 };
    KenError err2 = {};
    assert(ken_compile(
        KEN_UTF8_LIT(u8"^a.b$"),
        ken_compile_limits_default(),
        &nul_budget,
        &out_alloc,
        &scratch_alloc,
        &nul_compiled,
        &err2
    ) == KEN_STATUS_MATCH);
    size_t nws_size = ken_workspace_size(&nul_compiled.program, false);
    void *nws_buf = nullptr;
    assert(posix_memalign(&nws_buf, ws_align < sizeof(void *) ? sizeof(void *) : ws_align, nws_size) == 0);
    KenWorkspace *nws = nullptr;
    assert(ken_workspace_init(&nul_compiled.program, false, nws_buf, nws_size, &nws, &err2) == KEN_STATUS_MATCH);
    assert(ken_full_match(&nul_compiled.program, nws, utf8_nul, &nul_budget, &err2) == KEN_STATUS_MATCH);
    assert(ken_full_match(&nul_compiled.program, nws, utf8_empty, &nul_budget, &err2) == KEN_STATUS_NO_MATCH);
    free(nws_buf);
    ken_compiled_program_destroy(&nul_compiled, &out_alloc);
    assert(out_cnt.dealloc_calls == 3);
    return 0;
}
"#;

const C23_ERROR_CASES_SRC: &str = r#"
#include "ken.h"
#include <assert.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

static uint8_t* test_alloc(void* ctx, size_t size, size_t align) {
    (void)ctx;
    if (size == 0) return NULL;
    size_t a = align < sizeof(void*) ? sizeof(void*) : align;
    size_t padded = (size + a - 1) / a * a;
    return (uint8_t*)aligned_alloc(a, padded);
}

static void test_dealloc(void* ctx, uint8_t* ptr, size_t size, size_t align) {
    (void)ctx;
    (void)size;
    (void)align;
    free(ptr);
}

static uint8_t* null_alloc(void* ctx, size_t size, size_t align) {
    (void)ctx;
    (void)size;
    (void)align;
    return NULL;
}

int main(void) {
    KenError err = {0};
    KenBudget b = { 100000 };
    KenAllocator good_alloc = { NULL, test_alloc, test_dealloc };
    KenAllocator oom_alloc = { NULL, null_alloc, test_dealloc };
    KenAllocator empty_alloc = { NULL, NULL, NULL };

    /* 1. NULL 引数 & out_err == NULL */
    KenUtf8 u = {0};
    assert(ken_utf8_validate((const uint8_t*)"a", 1, NULL, &u, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);
    assert(ken_utf8_validate((const uint8_t*)"a", 1, &b, NULL, NULL) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_utf8_validate(NULL, 1, &b, &u, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);

    assert(ken_program_validate(NULL, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);
    assert(ken_program_validate(NULL, NULL) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_workspace_size(NULL, false) == 0);

    KenUtf8 pat = { (const uint8_t*)"(a+)(b)?", 8 };
    KenCompiledProgram compiled = {0};
    KenCompileLimits lim = ken_compile_limits_default();
    assert(ken_compile(pat, lim, NULL, &good_alloc, &good_alloc, &compiled, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_compile(pat, lim, &b, NULL, &good_alloc, &compiled, NULL) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_compile(pat, lim, &b, &good_alloc, NULL, &compiled, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_compile(pat, lim, &b, &good_alloc, &good_alloc, NULL, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_compile(pat, lim, &b, &empty_alloc, &good_alloc, &compiled, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_compile(pat, lim, &b, &good_alloc, &empty_alloc, &compiled, &err) == KEN_STATUS_INVALID_ARGUMENT);

    /* 2. OutOfMemory (scratch_alloc / out_alloc) */
    assert(ken_compile(pat, lim, &b, &good_alloc, &oom_alloc, &compiled, &err) == KEN_STATUS_OUT_OF_MEMORY);
    assert(strcmp(err.rule_id, "api.allocator") == 0);
    assert(err.message != NULL && strlen(err.message) > 0);
    assert(ken_compile(pat, lim, &b, &oom_alloc, &good_alloc, &compiled, &err) == KEN_STATUS_OUT_OF_MEMORY);
    assert(strcmp(err.rule_id, "api.allocator") == 0);
    assert(ken_compile(pat, lim, &b, &oom_alloc, &good_alloc, &compiled, NULL) == KEN_STATUS_OUT_OF_MEMORY);

    /* 正常コンパイルして以降の異常系テストに使う */
    b.remaining = 100000;
    assert(ken_compile(pat, lim, &b, &good_alloc, &good_alloc, &compiled, &err) == KEN_STATUS_MATCH);
    assert(compiled.program.capture_count == 3);

    /* 3. Workspace のアラインメント違反・サイズ不足・NULL */
    size_t ws_size_nocap = ken_workspace_size(&compiled.program, false);
    size_t ws_size_cap = ken_workspace_size(&compiled.program, true);
    size_t ws_align = ken_workspace_align();
    assert(ws_size_nocap > 0 && ws_size_cap > 0 && ws_align >= 2);
    size_t raw_len = ((ws_size_cap + ws_align * 2) / ws_align) * ws_align;
    uint8_t* raw_buf = (uint8_t*)aligned_alloc(ws_align, raw_len);
    assert(raw_buf != NULL);

    KenWorkspace* ws_bad = NULL;
    assert(ken_workspace_init(&compiled.program, true, NULL, ws_size_cap, &ws_bad, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);
    assert(ken_workspace_init(&compiled.program, true, raw_buf, ws_size_cap, NULL, NULL) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_workspace_init(&compiled.program, true, raw_buf + 1, ws_size_cap, &ws_bad, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);
    assert(ken_workspace_init(&compiled.program, true, raw_buf, ws_size_cap - 1, &ws_bad, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);

    /* 4. キャプチャ非対応 Workspace と cap_len < capture_count */
    KenWorkspace* ws_nocap = NULL;
    assert(ken_workspace_init(&compiled.program, false, raw_buf, ws_size_nocap, &ws_nocap, &err) == KEN_STATUS_MATCH);
    KenUtf8 text = { (const uint8_t*)"aab", 3 };
    KenCapture caps3[3] = {0};
    b.remaining = 100000;
    assert(ken_captures(&compiled.program, ws_nocap, text, &b, caps3, 3, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);
    assert(strcmp(err.message, "workspace not initialized for captures") == 0);
    assert(ken_captures(&compiled.program, ws_nocap, text, &b, caps3, 3, NULL) == KEN_STATUS_INVALID_ARGUMENT);

    KenWorkspace* ws_cap = NULL;
    assert(ken_workspace_init(&compiled.program, true, raw_buf, ws_size_cap, &ws_cap, &err) == KEN_STATUS_MATCH);
    KenCapture caps1[1] = {0};
    assert(ken_captures(&compiled.program, ws_cap, text, &b, caps1, 1, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);

    KenCursor cur = {0};
    ken_cursor_init(NULL, &compiled.program, text);
    ken_cursor_init(&cur, &compiled.program, text);
    assert(ken_cursor_next(NULL, ws_cap, &b, caps3, 3, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_cursor_next(&cur, NULL, &b, caps3, 3, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_cursor_next(&cur, ws_cap, NULL, caps3, 3, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_cursor_next(&cur, ws_cap, &b, NULL, 3, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_cursor_next(&cur, ws_cap, &b, caps1, 1, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "capi.validation") == 0);
    assert(ken_cursor_next(&cur, ws_cap, &b, caps1, 0, NULL) == KEN_STATUS_INVALID_ARGUMENT);

    /* 5. 検索系 NULL 引数・不正 KenUtf8・ken_group_index NULL */
    KenSpan sp = {0, 0};
    KenUtf8 bad_u = { NULL, 3 };
    assert(ken_is_match(&compiled.program, NULL, text, &b, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_is_match(&compiled.program, ws_cap, text, NULL, NULL) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_is_match(&compiled.program, ws_cap, bad_u, &b, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_full_match(&compiled.program, ws_cap, bad_u, &b, NULL) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_find(&compiled.program, ws_cap, text, &b, NULL, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_captures(&compiled.program, ws_cap, text, &b, NULL, 3, &err) == KEN_STATUS_INVALID_ARGUMENT);

    uint16_t gidx = 0;
    assert(ken_group_index(NULL, (const uint8_t*)"a", 1, &gidx) == false);
    assert(ken_group_index(&compiled.program, (const uint8_t*)"a", 1, NULL) == false);
    assert(ken_group_index(&compiled.program, NULL, 1, &gidx) == false);

    /* 6. 不正 KenProgram（inst_count==0 / JUMP 範囲外 / CLASS 範囲外） */
    KenProgram empty_prog = {0};
    assert(ken_program_validate(&empty_prog, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(ken_is_match(&empty_prog, ws_cap, text, &b, &err) == KEN_STATUS_INVALID_ARGUMENT);

    static const KenInst bad_jump_insts[] = {
        { KEN_OP_JUMP, 0, 0, 999U },
        { KEN_OP_MATCH, 0, 0, 0U },
    };
    KenProgram bad_jump_prog = { bad_jump_insts, 2, NULL, 0, NULL, 0, NULL, 0, 1 };
    assert(ken_program_validate(&bad_jump_prog, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "prog.invariants") == 0);
    b.remaining = 10000;
    assert(ken_is_match(&bad_jump_prog, ws_cap, text, &b, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "prog.invariants") == 0);

    static const KenInst bad_class_insts[] = {
        { KEN_OP_CLASS, 0, 10, 0U },
        { KEN_OP_MATCH, 0, 0, 0U },
    };
    KenProgram bad_class_prog = { bad_class_insts, 2, NULL, 0, NULL, 0, NULL, 0, 1 };
    assert(ken_program_validate(&bad_class_prog, &err) == KEN_STATUS_INVALID_ARGUMENT);
    b.remaining = 10000;
    assert(ken_find(&bad_class_prog, ws_cap, text, &b, &sp, &err) == KEN_STATUS_INVALID_ARGUMENT);
    assert(strcmp(err.rule_id, "prog.invariants") == 0);

    /* 7. BudgetExceeded（予算 0 での各 API） */
    KenBudget zero = { 0 };
    assert(ken_utf8_validate((const uint8_t*)"abc", 3, &zero, &u, &err) == KEN_STATUS_BUDGET_EXCEEDED);
    assert(strcmp(err.rule_id, "budget.model") == 0);
    assert(ken_compile(pat, lim, &zero, &good_alloc, &good_alloc, &compiled, &err) == KEN_STATUS_BUDGET_EXCEEDED);
    assert(strcmp(err.rule_id, "budget.model") == 0);
    assert(ken_is_match(&compiled.program, ws_cap, text, &zero, &err) == KEN_STATUS_BUDGET_EXCEEDED);
    assert(strcmp(err.rule_id, "budget.model") == 0);
    assert(ken_full_match(&compiled.program, ws_cap, text, &zero, &err) == KEN_STATUS_BUDGET_EXCEEDED);
    assert(strcmp(err.rule_id, "budget.model") == 0);
    assert(ken_find(&compiled.program, ws_cap, text, &zero, &sp, &err) == KEN_STATUS_BUDGET_EXCEEDED);
    assert(strcmp(err.rule_id, "budget.model") == 0);
    assert(ken_captures(&compiled.program, ws_cap, text, &zero, caps3, 3, &err) == KEN_STATUS_BUDGET_EXCEEDED);
    assert(strcmp(err.rule_id, "budget.model") == 0);
    ken_cursor_init(&cur, &compiled.program, text);
    assert(ken_cursor_next(&cur, ws_cap, &zero, caps3, 3, &err) == KEN_STATUS_BUDGET_EXCEEDED);
    assert(strcmp(err.rule_id, "budget.model") == 0);

    /* 8. destroy の NULL 安全性 */
    ken_compiled_program_destroy(NULL, &good_alloc);
    ken_compiled_program_destroy(&compiled, NULL);
    ken_compiled_program_destroy(&compiled, &good_alloc);
    free(raw_buf);
    return 0;
}
"#;

fn run_c23_source(tag: &str, src: &str) {
    let root = repo_root();
    // 純粋 no_std の staticlib (libken.a) を最終成果物クレート ken-ffi から生成してリンク検証する
    let is_release = !cfg!(debug_assertions);
    let mut build_cmd = Command::new("cargo");
    build_cmd
        .arg("build")
        .arg("--locked")
        .arg("-p")
        .arg("ken-ffi");
    if is_release {
        build_cmd.arg("--release");
    }
    let status = build_cmd
        .current_dir(&root)
        .status()
        .expect("run cargo build --locked -p ken-ffi");
    assert!(status.success(), "cargo build for ken-ffi failed");

    let tmp_dir = std::env::temp_dir().join(format!("ken_c23_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).expect("create temp dir");

    let c_path = tmp_dir.join("test_ken.c");
    let bin_path = tmp_dir.join("test_ken");
    fs::write(&c_path, src).expect("write C23 test source");

    let lib_path = if is_release {
        root.join("target/release/libken.a")
    } else {
        root.join("target/debug/libken.a")
    };
    let inc_path = root.join("ffi/include");

    let cc = c_compiler();
    let cc_status = Command::new(&cc)
        .arg("-std=c23")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg("-I")
        .arg(&inc_path)
        .arg(&c_path)
        .arg(&lib_path)
        .arg("-o")
        .arg(&bin_path)
        .status()
        .unwrap_or_else(|e| panic!("run C compiler ({}): {e}", cc.to_string_lossy()));
    assert!(
        cc_status.success(),
        "C23 link failed ({tag}, CC={})",
        cc.to_string_lossy()
    );

    let run_status = Command::new(&bin_path).status().expect("run C23 binary");
    let _ = fs::remove_dir_all(&tmp_dir);
    assert!(run_status.success(), "C23 test binary failed ({tag})");
}

#[test]
fn c23_ffi_link_and_run() {
    run_c23_source("link", C23_TEST_SRC);
}

#[test]
fn c23_ffi_error_cases() {
    run_c23_source("errors", C23_ERROR_CASES_SRC);
}

fn assert_c23_compile_error(tag: &str, src: &str, expected_diag: &str) {
    let root = repo_root();
    let inc_path = root.join("ffi/include");
    let tmp_dir = std::env::temp_dir().join(format!("ken_c23_neg_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).expect("create temp dir");

    let c_path = tmp_dir.join("neg.c");
    fs::write(&c_path, src).expect("write negative C23 source");

    let cc = c_compiler();
    let output = Command::new(&cc)
        .arg("-std=c23")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg("-fsyntax-only")
        .arg("-I")
        .arg(&inc_path)
        .arg(&c_path)
        .output()
        .unwrap_or_else(|e| panic!("run C compiler ({}): {e}", cc.to_string_lossy()));
    let _ = fs::remove_dir_all(&tmp_dir);

    assert!(
        !output.status.success(),
        "expected C23 compile failure for {tag}, but compilation succeeded"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(expected_diag),
        "expected diagnostic containing `{expected_diag}` for {tag}, got:\n{stderr}"
    );
}

#[test]
fn c23_ffi_nodiscard_compile_error() {
    let cases: &[(&str, &str)] = &[
        ("compile_limits_default", "ken_compile_limits_default();"),
        (
            "compile",
            "ken_compile(u, lim, &b, &alloc, &alloc, &cprog, &err);",
        ),
        (
            "utf8_validate",
            "ken_utf8_validate(u.bytes, u.len, &b, &u, &err);",
        ),
        (
            "utf8_from_valid_unchecked",
            "ken_utf8_from_valid_unchecked(u.bytes, u.len);",
        ),
        ("program_validate", "ken_program_validate(&prog, &err);"),
        ("workspace_size", "ken_workspace_size(&prog, false);"),
        ("workspace_align", "ken_workspace_align();"),
        (
            "workspace_init",
            "ken_workspace_init(&prog, false, nullptr, 0, &ws, &err);",
        ),
        ("is_match", "ken_is_match(&prog, ws, u, &b, &err);"),
        ("full_match", "ken_full_match(&prog, ws, u, &b, &err);"),
        ("find", "ken_find(&prog, ws, u, &b, &sp, &err);"),
        ("captures", "ken_captures(&prog, ws, u, &b, &cap, 1, &err);"),
        (
            "group_index",
            "ken_group_index(&prog, u.bytes, u.len, &gidx);",
        ),
        (
            "cursor_next",
            "ken_cursor_next(&cur, ws, &b, &cap, 1, &err);",
        ),
    ];

    for (name, call) in cases {
        let src = format!(
            r#"#include "ken.h"

void test_fn(void) {{
    KenUtf8 u = KEN_UTF8_LIT(u8"a");
    KenCompileLimits lim = {{}};
    KenBudget b = {{}};
    KenAllocator alloc = {{}};
    KenCompiledProgram cprog = {{}};
    KenProgram prog = {{}};
    KenError err = {{}};
    KenWorkspace *ws = nullptr;
    KenSpan sp = {{}};
    KenCapture cap = {{}};
    KenCursor cur = {{}};
    uint16_t gidx = 0;
    (void)u; (void)lim; (void)b; (void)alloc; (void)cprog; (void)prog;
    (void)err; (void)ws; (void)sp; (void)cap; (void)cur; (void)gidx;
    {call}
}}
"#
        );
        assert_c23_compile_error(name, &src, "unused-result");
    }
}

#[test]
fn c23_ffi_utf8_lit_rejects_non_literal() {
    let ptr_src = r#"#include "ken.h"

KenUtf8 test_ptr(const uint8_t *p) {
    return KEN_UTF8_LIT(p);
}
"#;
    assert_c23_compile_error("utf8_lit_ptr", ptr_src, "error:");

    let arr_src = r#"#include "ken.h"

KenUtf8 test_arr(void) {
    const unsigned char arr[] = u8"abc";
    return KEN_UTF8_LIT(arr);
}
"#;
    assert_c23_compile_error("utf8_lit_arr", arr_src, "error:");
}

#[test]
fn external_bin_can_depend_with_no_default_features() {
    let root = repo_root();
    let tmp_dir = std::env::temp_dir().join(format!("ken_ext_dep_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(tmp_dir.join("src")).expect("create ext crate dir");

    let cargo_toml = format!(
        r#"[package]
name = "ken_consumer"
version = "0.1.0"
edition = "2024"

[dependencies]
ken = {{ path = "{}", default-features = false }}
"#,
        root.join("ken").display()
    );
    fs::write(tmp_dir.join("Cargo.toml"), cargo_toml).expect("write Cargo.toml");
    fs::write(
        tmp_dir.join("src/main.rs"),
        r#"fn main() {
    let mut b = ken::Budget::new(100);
    let s = ken::validate_utf8(b"hello", &mut b).unwrap();
    assert_eq!(s, "hello");
}
"#,
    )
    .expect("write main.rs");

    let status = Command::new("cargo")
        .arg("run")
        .current_dir(&tmp_dir)
        .status()
        .expect("run external consumer crate");
    let _ = fs::remove_dir_all(&tmp_dir);
    assert!(status.success(), "external bin build/run failed");
}
