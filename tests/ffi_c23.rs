//! C23 FFI（`include/ken.h` と `libken.a`）のリンクおよび動作検証テスト。

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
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

    /* 4. 不正な KenProgram を検索関数へ渡してもパニックせず INVALID_ARGUMENT を返す */
    static const KenInst bad_insts[] = {
        { KEN_OP_JUMP,  0, 0, 1000 },
        { KEN_OP_MATCH, 0, 0, 0 },
    };
    static const KenProgram bad_prog = {
        .insts            = bad_insts,
        .inst_count       = 2,
        .ranges           = nullptr,
        .range_count      = 0,
        .group_names      = nullptr,
        .group_name_count = 0,
        .name_bytes       = nullptr,
        .name_bytes_len   = 0,
        .capture_count    = 1,
    };
    KenBudget bbudget = { .remaining = 1000 };
    assert(ken_is_match(&bad_prog, cws, line_u, &bbudget, &err) == KEN_STATUS_INVALID_ARGUMENT);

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

    KenCapture full_caps[3] = {0};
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
    return 0;
}
"#;

#[test]
fn c23_ffi_link_and_run() {
    let root = repo_root();
    // 純粋 no_std の staticlib (libken.a) を生成してリンク検証する
    let status = Command::new("cargo")
        .arg("build")
        .arg("--lib")
        .arg("--no-default-features")
        .current_dir(&root)
        .status()
        .expect("run cargo build --lib --no-default-features");
    assert!(
        status.success(),
        "cargo build --lib --no-default-features failed"
    );

    let tmp_dir = std::env::temp_dir().join(format!("ken_c23_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).expect("create temp dir");

    let c_path = tmp_dir.join("test_ken.c");
    let bin_path = tmp_dir.join("test_ken");
    fs::write(&c_path, C23_TEST_SRC).expect("write C23 test source");

    let lib_path = root.join("target/debug/libken.a");
    let inc_path = root.join("include");

    let cc_status = Command::new("clang")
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
        .expect("run clang");
    assert!(cc_status.success(), "clang C23 link failed");

    let run_status = Command::new(&bin_path).status().expect("run C23 binary");
    let _ = fs::remove_dir_all(&tmp_dir);
    assert!(run_status.success(), "C23 test binary failed");
}
