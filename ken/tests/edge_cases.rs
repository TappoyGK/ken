//! OOM 注入・構造上限境界・`eps_stack` 連鎖などの境界・異常系テスト。

use std::alloc::{Layout, alloc, dealloc};

use ken::{
    Allocator, Budget, Capture, CompileLimits, Cursor, ErrorKind, ProgramRef, Workspace, captures,
    compile_into, find, is_match, validate_program,
};

struct FailAtAlloc {
    fail_on: Option<usize>,
    alloc_calls: usize,
    dealloc_calls: usize,
    live_bytes: usize,
}

impl FailAtAlloc {
    fn new(fail_on: Option<usize>) -> Self {
        Self {
            fail_on,
            alloc_calls: 0,
            dealloc_calls: 0,
            live_bytes: 0,
        }
    }
}

unsafe impl Allocator for FailAtAlloc {
    fn alloc(&mut self, size: usize, align: usize) -> *mut u8 {
        if size == 0 {
            return std::ptr::null_mut();
        }
        self.alloc_calls += 1;
        if self.fail_on == Some(self.alloc_calls) {
            return std::ptr::null_mut();
        }
        let layout = Layout::from_size_align(size, align).expect("valid layout");
        let ptr = unsafe { alloc(layout) };
        if !ptr.is_null() {
            self.live_bytes += size;
        }
        ptr
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8, size: usize, align: usize) {
        if size == 0 || ptr.is_null() {
            return;
        }
        self.dealloc_calls += 1;
        self.live_bytes -= size;
        let layout = Layout::from_size_align(size, align).expect("valid layout");
        unsafe { dealloc(ptr, layout) }
    }
}

fn alloc_ws_buf(prog: ProgramRef<'_>, with_captures: bool) -> Vec<u8> {
    let size = Workspace::required_bytes(prog, with_captures).expect("ws size");
    let align = Workspace::required_align();
    let mut buf = vec![0u8; size + align];
    let offset = (align - (buf.as_ptr() as usize % align)) % align;
    buf.split_off(offset)
}

#[test]
fn compile_oom_injection_has_zero_leaks() {
    let pattern =
        "(?<head>[a-z0-9_]+)-(?<mid>(?:foo|bar|baz){2,4})-(?<tail>[^x-z\\u{3042}-\\u{3093}]+)";

    // まず通常成功時の確保回数を計測する
    let mut base_out = FailAtAlloc::new(None);
    let mut base_scratch = FailAtAlloc::new(None);
    let base_prog = compile_into(
        pattern,
        CompileLimits::default(),
        &mut Budget::new(1_000_000),
        &mut base_out,
        &mut base_scratch,
    )
    .expect("baseline compile must succeed");
    assert!(base_out.alloc_calls >= 1);
    assert!(base_scratch.alloc_calls >= 2);
    assert_eq!(base_scratch.alloc_calls, base_scratch.dealloc_calls);
    assert_eq!(base_scratch.live_bytes, 0);
    unsafe { base_prog.destroy(&mut base_out) };
    assert_eq!(base_out.alloc_calls, base_out.dealloc_calls);
    assert_eq!(base_out.live_bytes, 0);

    // scratch_alloc の全確保失敗点で OutOfMemory かつリークゼロを検証する
    for fail_step in 1..=base_scratch.alloc_calls {
        let mut out_alloc = FailAtAlloc::new(None);
        let mut scratch_alloc = FailAtAlloc::new(Some(fail_step));
        let err = compile_into(
            pattern,
            CompileLimits::default(),
            &mut Budget::new(1_000_000),
            &mut out_alloc,
            &mut scratch_alloc,
        )
        .expect_err("scratch OOM must fail");
        assert_eq!(
            err.kind,
            ErrorKind::OutOfMemory,
            "scratch fail_step={fail_step}"
        );
        assert_eq!(
            err.rule_id(),
            "api.allocator",
            "scratch fail_step={fail_step}"
        );
        assert_eq!(
            scratch_alloc.alloc_calls - 1,
            scratch_alloc.dealloc_calls,
            "scratch alloc/dealloc mismatch at fail_step={fail_step}"
        );
        assert_eq!(
            scratch_alloc.live_bytes, 0,
            "scratch live_bytes leak at fail_step={fail_step}"
        );
        assert_eq!(
            out_alloc.alloc_calls, out_alloc.dealloc_calls,
            "out alloc/dealloc mismatch at scratch fail_step={fail_step}"
        );
        assert_eq!(
            out_alloc.live_bytes, 0,
            "out live_bytes leak at scratch fail_step={fail_step}"
        );
    }

    // out_alloc の全確保失敗点で OutOfMemory かつリークゼロを検証する
    for fail_step in 1..=base_out.alloc_calls {
        let mut out_alloc = FailAtAlloc::new(Some(fail_step));
        let mut scratch_alloc = FailAtAlloc::new(None);
        let err = compile_into(
            pattern,
            CompileLimits::default(),
            &mut Budget::new(1_000_000),
            &mut out_alloc,
            &mut scratch_alloc,
        )
        .expect_err("out OOM must fail");
        assert_eq!(
            err.kind,
            ErrorKind::OutOfMemory,
            "out fail_step={fail_step}"
        );
        assert_eq!(err.rule_id(), "api.allocator", "out fail_step={fail_step}");
        assert_eq!(
            scratch_alloc.alloc_calls, scratch_alloc.dealloc_calls,
            "scratch leak at out fail_step={fail_step}"
        );
        assert_eq!(scratch_alloc.live_bytes, 0);
        assert_eq!(out_alloc.alloc_calls - 1, out_alloc.dealloc_calls);
        assert_eq!(out_alloc.live_bytes, 0);
    }
}

#[test]
fn compile_limits_exact_boundaries() {
    let mut out_alloc = FailAtAlloc::new(None);
    let mut scratch_alloc = FailAtAlloc::new(None);

    // 1. max_depth: 深さ 3 の括弧
    let ok_depth = compile_into(
        "(((a)))",
        CompileLimits {
            max_depth: 3,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("depth == max_depth must succeed");
    unsafe { ok_depth.destroy(&mut out_alloc) };

    let err_depth = compile_into(
        "(((a)))",
        CompileLimits {
            max_depth: 2,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect_err("depth > max_depth must fail");
    assert_eq!(err_depth.kind, ErrorKind::LimitExceeded);
    assert_eq!(err_depth.rule_id(), "limit.compile");

    // 2. max_insts: 実生成命令数 m ちょうどで成功、m - 1 で失敗
    let probe = compile_into(
        "a+b*c?",
        CompileLimits::default(),
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("probe compile");
    let exact_insts = probe.as_ref().insts.len() as u32;
    unsafe { probe.destroy(&mut out_alloc) };

    let ok_insts = compile_into(
        "a+b*c?",
        CompileLimits {
            max_insts: exact_insts,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("insts == max_insts must succeed");
    unsafe { ok_insts.destroy(&mut out_alloc) };

    let err_insts = compile_into(
        "a+b*c?",
        CompileLimits {
            max_insts: exact_insts - 1,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect_err("insts > max_insts must fail");
    assert_eq!(err_insts.kind, ErrorKind::LimitExceeded);
    assert_eq!(err_insts.rule_id(), "limit.compile");

    // 3. max_captures: グループ 0 を含めて 4 キャプチャ
    let ok_caps = compile_into(
        "((a)(b))",
        CompileLimits {
            max_captures: 4,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("captures == max_captures must succeed");
    assert_eq!(ok_caps.as_ref().capture_count, 4);
    unsafe { ok_caps.destroy(&mut out_alloc) };

    let err_caps = compile_into(
        "((a)(b))",
        CompileLimits {
            max_captures: 3,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect_err("captures > max_captures must fail");
    assert_eq!(err_caps.kind, ErrorKind::LimitExceeded);
    assert_eq!(err_caps.rule_id(), "limit.compile");

    // 4. max_ranges: 3 つの非連続レンジ
    let ok_ranges = compile_into(
        "[a-ce-gi-k]",
        CompileLimits {
            max_ranges: 3,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("ranges == max_ranges must succeed");
    assert_eq!(ok_ranges.as_ref().ranges.len(), 3);
    unsafe { ok_ranges.destroy(&mut out_alloc) };

    let err_ranges = compile_into(
        "[a-ce-gi-k]",
        CompileLimits {
            max_ranges: 2,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect_err("ranges > max_ranges must fail");
    assert_eq!(err_ranges.kind, ErrorKind::LimitExceeded);
    assert_eq!(err_ranges.rule_id(), "limit.compile");

    // 5. max_name_len: 4 バイトの名前
    let ok_name = compile_into(
        "(?<abcd>x)",
        CompileLimits {
            max_name_len: 4,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("name_len == max_name_len must succeed");
    unsafe { ok_name.destroy(&mut out_alloc) };

    let err_name = compile_into(
        "(?<abcd>x)",
        CompileLimits {
            max_name_len: 3,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect_err("name_len > max_name_len must fail");
    assert_eq!(err_name.kind, ErrorKind::LimitExceeded);
    assert_eq!(err_name.rule_id(), "limit.compile");

    assert_eq!(out_alloc.live_bytes, 0);
    assert_eq!(scratch_alloc.live_bytes, 0);
}

#[test]
fn deep_save_and_split_epsilon_chains_do_not_overflow_eps_stack() {
    let mut out_alloc = FailAtAlloc::new(None);
    let mut scratch_alloc = FailAtAlloc::new(None);

    // 多重キャプチャ SAVE 連鎖（30 段）
    let mut deep_caps_pat = String::new();
    for _ in 0..30 {
        deep_caps_pat.push('(');
    }
    deep_caps_pat.push_str("a?");
    for _ in 0..30 {
        deep_caps_pat.push(')');
    }
    let compiled = compile_into(
        &deep_caps_pat,
        CompileLimits::default(),
        &mut Budget::new(1_000_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("compile deep SAVE chain");
    let prog = compiled.as_ref();
    validate_program(prog).expect("valid deep SAVE program");
    assert_eq!(prog.capture_count, 31);

    let mut ws_buf = alloc_ws_buf(prog, true);
    let ws = Workspace::from_buf(prog, true, &mut ws_buf).expect("ws init");
    let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];
    let matched = captures(prog, ws, "a", &mut Budget::new(1_000_000), &mut caps)
        .expect("captures must not fail");
    assert!(matched);
    for (i, c) in caps.iter().enumerate() {
        assert!(c.participated, "group {i} must participate");
        assert_eq!((c.span.begin, c.span.end), (0, 1));
    }
    unsafe { compiled.destroy(&mut out_alloc) };

    // 多重 SPLIT / 空一致連鎖
    let split_pat = "((?:(?:a?|b?|c?)*){1,4})|(?:(?:d?|e?)+)";
    let compiled2 = compile_into(
        split_pat,
        CompileLimits::default(),
        &mut Budget::new(1_000_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("compile deep SPLIT chain");
    let prog2 = compiled2.as_ref();
    validate_program(prog2).expect("valid SPLIT program");

    let mut ws_buf2 = alloc_ws_buf(prog2, true);
    let ws2 = Workspace::from_buf(prog2, true, &mut ws_buf2).expect("ws init");
    assert!(is_match(prog2, ws2, "abcde", &mut Budget::new(1_000_000)).unwrap());
    let sp = find(prog2, ws2, "abcde", &mut Budget::new(1_000_000))
        .unwrap()
        .unwrap();
    assert_eq!((sp.begin, sp.end), (0, 3));

    let mut cur = Cursor::new(prog2, "ab");
    let mut caps2 = vec![Capture::none(); usize::from(prog2.capture_count)];
    let mut found = Vec::new();
    while cur
        .next(ws2, &mut Budget::new(1_000_000), &mut caps2)
        .unwrap()
    {
        found.push((caps2[0].span.begin, caps2[0].span.end));
    }
    assert_eq!(found, vec![(0, 2), (2, 2)]);

    unsafe { compiled2.destroy(&mut out_alloc) };
    assert_eq!(out_alloc.live_bytes, 0);
    assert_eq!(scratch_alloc.live_bytes, 0);
}

#[test]
fn workspace_reuse_after_budget_exceeded_remains_consistent() {
    let mut out_alloc = FailAtAlloc::new(None);
    let mut scratch_alloc = FailAtAlloc::new(None);

    // パターン "a" で予算 0..=8 の途中打ち切り後に同じ Workspace で captures("a") を呼び、
    // 新しい Workspace と一致・キャプチャ・予算残量が完全一致することを検証する。
    let compiled = compile_into(
        "a",
        CompileLimits::default(),
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("compile");
    let prog = compiled.as_ref();

    let mut fresh_buf = alloc_ws_buf(prog, true);
    let fresh_ws = Workspace::from_buf(prog, true, &mut fresh_buf).expect("fresh ws init");
    let mut fresh_budget = Budget::new(1_000_000);
    let mut fresh_caps = [Capture::none(); 1];
    let fresh_ok = captures(prog, fresh_ws, "a", &mut fresh_budget, &mut fresh_caps)
        .expect("fresh captures must succeed");
    assert!(fresh_ok);
    assert!(fresh_caps[0].participated);
    assert_eq!((fresh_caps[0].span.begin, fresh_caps[0].span.end), (0, 1));

    for fail_budget in 0..=8u64 {
        let mut ws_buf = alloc_ws_buf(prog, true);
        let ws = Workspace::from_buf(prog, true, &mut ws_buf).expect("ws init");
        let mut caps = [Capture::none(); 1];
        let err = captures(prog, ws, "a", &mut Budget::new(fail_budget), &mut caps)
            .expect_err("must exceed budget");
        assert_eq!(
            err.kind,
            ErrorKind::BudgetExceeded,
            "fail_budget={fail_budget}"
        );

        let mut reuse_budget = Budget::new(1_000_000);
        let mut reuse_caps = [Capture::none(); 1];
        let reuse_ok = captures(prog, ws, "a", &mut reuse_budget, &mut reuse_caps)
            .expect("reuse after budget exceeded must succeed");
        assert_eq!(
            reuse_ok, fresh_ok,
            "match mismatch at fail_budget={fail_budget}"
        );
        assert_eq!(
            reuse_caps, fresh_caps,
            "caps mismatch at fail_budget={fail_budget}"
        );
        assert_eq!(
            reuse_budget.remaining, fresh_budget.remaining,
            "budget mismatch at fail_budget={fail_budget}"
        );
    }

    unsafe { compiled.destroy(&mut out_alloc) };
}

#[test]
fn inline_flags_boundaries_and_scoping() {
    let mut out_alloc = FailAtAlloc::new(None);
    let mut scratch_alloc = FailAtAlloc::new(None);

    // 1. (?i:a) は 2 レンジへ展開されるため max_ranges = 1 で LimitExceeded、2 で成功
    let err = compile_into(
        "(?i:a)",
        CompileLimits {
            max_ranges: 1,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect_err("(?i:a) requires 2 ranges");
    assert_eq!(err.kind, ErrorKind::LimitExceeded);
    assert_eq!(err.rule_id(), "limit.compile");

    let ok = compile_into(
        "(?i:a)",
        CompileLimits {
            max_ranges: 2,
            ..CompileLimits::default()
        },
        &mut Budget::new(100_000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("(?i:a) with max_ranges=2 must succeed");
    assert_eq!(ok.as_ref().ranges.len(), 2);
    unsafe { ok.destroy(&mut out_alloc) };

    // 2. スコープ復帰・逆順フラグ (?mi:...)・エスケープ文字 (?i:\x61)・[Z-a] の非一致確認
    let cases: &[(&str, &str, bool)] = &[
        ("^(?i:wav)_ok$", "WAV_OK", false),
        ("^(?i:[Z-a])$", "B", false),
        ("^(?i:[Z-a])$", "b", false),
        ("^(?i:\\u{61})$", "A", true),
        ("(?mi:^foo$)", "xx\nFOO\nyy", true),
        ("(?m:^a$)\\n^b$", "a\nb", false),
        ("(?m:^a$)\n(?m:^b$)", "a\nb", true),
    ];
    for &(pat, input, expected) in cases {
        let compiled = compile_into(
            pat,
            CompileLimits::default(),
            &mut Budget::new(100_000),
            &mut out_alloc,
            &mut scratch_alloc,
        )
        .unwrap_or_else(|e| panic!("compile failed for {pat}: {e:?}"));
        let prog = compiled.as_ref();
        let mut ws_buf = alloc_ws_buf(prog, false);
        let ws = Workspace::from_buf(prog, false, &mut ws_buf).expect("ws init");
        let matched = ken::is_match(prog, ws, input, &mut Budget::new(100_000))
            .unwrap_or_else(|e| panic!("is_match failed for {pat}: {e:?}"));
        assert_eq!(matched, expected, "pat={pat}, input={input:?}");
        unsafe { compiled.destroy(&mut out_alloc) };
    }
    assert_eq!(out_alloc.live_bytes, 0);
    assert_eq!(scratch_alloc.live_bytes, 0);
}
