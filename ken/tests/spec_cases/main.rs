//! `docs/spec-cases.md` および `docs/spec-cases/*.md` の自動検証テスト。

mod determinism;
mod ffi_runner;
mod parser;
mod rust_runner;

use std::alloc::{Layout, alloc, dealloc};
use std::collections::HashSet;
use std::ffi::CStr;
use std::fs;

use ken::ffi::{KenCError, KenStatus};
use ken::{
    Allocator, Budget, Capture, CompileLimits, Cursor, ErrorKind, KenError, ProgramRef, Workspace,
    compile_into, is_match,
};

use ffi_runner::run_row_c_ffi;
use parser::{collect_spec_rules, parse_cases_file, parse_index_table, repo_root};
use rust_runner::run_row;

pub(crate) struct StdAlloc;

unsafe impl Allocator for StdAlloc {
    fn alloc(&mut self, size: usize, align: usize) -> *mut u8 {
        if size == 0 {
            return std::ptr::null_mut();
        }
        let layout = Layout::from_size_align(size, align).expect("valid layout");
        unsafe { alloc(layout) }
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8, size: usize, align: usize) {
        if size == 0 || ptr.is_null() {
            return;
        }
        let layout = Layout::from_size_align(size, align).expect("valid layout");
        unsafe { dealloc(ptr, layout) }
    }
}

pub(crate) struct ExpectedRow {
    pub(crate) op: String,
    pub(crate) limits_spec: String,
    pub(crate) result: String,
    pub(crate) value: String,
}

pub(crate) struct SpecCase {
    pub(crate) id: String,
    pub(crate) main_rule: String,
    pub(crate) expected_rule: Option<String>,
    pub(crate) pattern: Option<Vec<u8>>,
    pub(crate) input: Option<Vec<u8>>,
    pub(crate) rows: Vec<ExpectedRow>,
}

pub(crate) fn parse_limits_and_budget(spec: &str) -> (CompileLimits, Budget) {
    let mut limits = CompileLimits::default();
    let mut budget = Budget::new(1_000_000);
    if spec == "既定" {
        return (limits, budget);
    }
    for part in spec.split(',') {
        let p = part.trim();
        if let Some((k, v)) = p.split_once('=') {
            match k.trim() {
                "max_depth" => limits.max_depth = v.trim().parse().expect("u32"),
                "max_insts" => limits.max_insts = v.trim().parse().expect("u32"),
                "max_captures" => limits.max_captures = v.trim().parse().expect("u16"),
                "max_ranges" => limits.max_ranges = v.trim().parse().expect("u32"),
                "budget" => budget = Budget::new(v.trim().parse().expect("u64")),
                other => panic!("unknown limit key: {other}"),
            }
        }
    }
    (limits, budget)
}

pub(crate) fn assert_error(case: &SpecCase, row: &ExpectedRow, err: KenError) -> String {
    let expected_kind = match row.result.as_str() {
        "SyntaxError" => ErrorKind::SyntaxError,
        "InvalidUtf8" => ErrorKind::InvalidUtf8,
        "LimitExceeded" => ErrorKind::LimitExceeded,
        "BudgetExceeded" => ErrorKind::BudgetExceeded,
        other => panic!("{}: unexpected error result {other}", case.id),
    };
    assert_eq!(err.kind, expected_kind, "{}: error kind mismatch", case.id);
    if let Some(ref exp_rule) = case.expected_rule {
        assert_eq!(err.rule_id(), exp_rule, "{}: rule_id mismatch", case.id);
    }
    if let Some(off_str) = row.value.strip_prefix("offset=") {
        let off: usize = off_str.parse().expect("offset usize");
        assert_eq!(
            err.byte_offset,
            Some(off),
            "{}: byte_offset mismatch",
            case.id
        );
    }
    assert!(
        !err.message().is_empty(),
        "{}: empty error message",
        case.id
    );
    err.message().to_string()
}

pub(crate) fn assert_c_error(
    case: &SpecCase,
    row: &ExpectedRow,
    status: KenStatus,
    err: KenCError,
) -> String {
    let expected_status = match row.result.as_str() {
        "SyntaxError" => KenStatus::SyntaxError,
        "InvalidUtf8" => KenStatus::InvalidUtf8,
        "LimitExceeded" => KenStatus::LimitExceeded,
        "BudgetExceeded" => KenStatus::BudgetExceeded,
        other => panic!("{}: unexpected C error result {other}", case.id),
    };
    assert_eq!(status, expected_status, "{}: C status mismatch", case.id);
    assert_eq!(
        err.status, expected_status,
        "{}: C err.status mismatch",
        case.id
    );
    if let Some(ref exp_rule) = case.expected_rule {
        let actual_rule = unsafe { CStr::from_ptr(err.rule_id) }
            .to_str()
            .expect("utf8 rule_id");
        assert_eq!(actual_rule, exp_rule, "{}: C rule_id mismatch", case.id);
    }
    if let Some(off_str) = row.value.strip_prefix("offset=") {
        let off: usize = off_str.parse().expect("offset usize");
        assert!(err.has_offset, "{}: C err missing offset", case.id);
        assert_eq!(err.byte_offset, off, "{}: C byte_offset mismatch", case.id);
    }
    assert!(!err.message.is_null(), "{}: C err null message", case.id);
    let actual_msg = unsafe { CStr::from_ptr(err.message) }
        .to_str()
        .expect("utf8 message");
    assert!(!actual_msg.is_empty(), "{}: C empty message", case.id);
    actual_msg.to_string()
}

pub(crate) fn alloc_ws_buf(prog: ProgramRef<'_>, with_captures: bool) -> Vec<u8> {
    let size = Workspace::required_bytes(prog, with_captures).expect("ws size");
    let align = Workspace::required_align();
    let mut buf = vec![0u8; size + align];
    let offset = (align - (buf.as_ptr() as usize % align)) % align;
    buf.split_off(offset)
}

pub(crate) fn format_captures(caps: &[Capture]) -> String {
    caps.iter()
        .enumerate()
        .map(|(i, c)| {
            if c.participated {
                format!("{i}:[{}, {})", c.span.begin, c.span.end)
            } else {
                format!("{i}:none")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn verify_all_spec_cases() {
    let rules = collect_spec_rules();
    let index_md = fs::read_to_string(repo_root().join("docs/spec-cases.md")).expect("read index");
    let index_entries = parse_index_table(&index_md);
    assert!(!index_entries.is_empty(), "index table must not be empty");

    let mut seen_ids = HashSet::new();

    for (rel_path, prefix, expected_count) in index_entries {
        let full_path = repo_root().join("docs").join(&rel_path);
        let text = fs::read_to_string(&full_path).expect("read spec-cases file");
        let cases = parse_cases_file(&text);
        assert_eq!(
            cases.len(),
            expected_count,
            "case count mismatch in {rel_path}"
        );

        for case in &cases {
            assert!(
                case.id.starts_with(&format!("{prefix}-")),
                "id {} does not match prefix {prefix}",
                case.id
            );
            assert!(seen_ids.insert(case.id.clone()), "duplicate id {}", case.id);
            assert!(
                rules.contains(&case.main_rule),
                "{}: unknown main_rule {}",
                case.id,
                case.main_rule
            );
            if let Some(ref er) = case.expected_rule {
                assert!(
                    rules.contains(er),
                    "{}: unknown expected_rule {er}",
                    case.id
                );
            }

            for row in &case.rows {
                let (rust_rem, rust_msg) = run_row(case, row);
                let (c_rem, c_msg) = run_row_c_ffi(case, row);
                assert_eq!(
                    rust_rem, c_rem,
                    "{} ({}): remaining budget mismatch between Rust API and C23 FFI",
                    case.id, row.op
                );
                assert_eq!(
                    rust_msg, c_msg,
                    "{} ({}): error message mismatch between Rust API and C23 FFI",
                    case.id, row.op
                );
            }
        }
    }
}

#[test]
fn invalid_program_returns_invalid_argument_without_panic() {
    let mut insts = vec![
        ken::KenInst {
            op: ken::KEN_OP_CLASS,
            flags: ken::KEN_CLASS_POSITIVE,
            aux: 1,
            arg: 0,
        },
        ken::KenInst {
            op: ken::KEN_OP_MATCH,
            flags: 0,
            aux: 0,
            arg: 0,
        },
    ];
    let ranges = [ken::KenRange {
        lo: 'a' as u32,
        hi: 'a' as u32,
    }];
    let valid_prog = ProgramRef {
        insts: &insts,
        ranges: &ranges,
        group_names: &[],
        name_bytes: &[],
        capture_count: 1,
    };
    let mut ws_buf = alloc_ws_buf(valid_prog, false);
    let ws = Workspace::from_buf(valid_prog, false, &mut ws_buf).expect("ws init");

    // 初期化後に同じアドレス上の命令を書き換えてもパニックせず InvalidArgument を返す
    insts[0].aux = 50;
    let mutated_prog = ProgramRef {
        insts: &insts,
        ranges: &ranges,
        group_names: &[],
        name_bytes: &[],
        capture_count: 1,
    };
    let err = is_match(mutated_prog, ws, "a", &mut Budget::new(1000))
        .expect_err("must reject mutated CLASS range");
    assert_eq!(err.kind, ErrorKind::InvalidArgument);

    insts[0].op = ken::KEN_OP_JUMP;
    insts[0].aux = 0;
    insts[0].arg = 1000;
    let mutated_jump = ProgramRef {
        insts: &insts,
        ranges: &ranges,
        group_names: &[],
        name_bytes: &[],
        capture_count: 1,
    };
    let err = is_match(mutated_jump, ws, "a", &mut Budget::new(1000))
        .expect_err("must reject mutated JUMP target");
    assert_eq!(err.kind, ErrorKind::InvalidArgument);
}

#[test]
fn cursor_next_rejects_short_capture_slice() {
    let mut out_alloc = StdAlloc;
    let mut scratch_alloc = StdAlloc;
    let compiled = compile_into(
        "(a+)(b)?",
        CompileLimits::default(),
        &mut Budget::new(10000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("compile");
    let prog = compiled.as_ref();
    let mut ws_buf = alloc_ws_buf(prog, true);
    let ws = Workspace::from_buf(prog, true, &mut ws_buf).expect("ws init");
    let mut cursor = Cursor::new(prog, "ab ab");
    let mut small = [Capture::none(); 1];
    let err = cursor
        .next(ws, &mut Budget::new(10000), &mut small)
        .expect_err("must reject cap_len < capture_count");
    assert_eq!(err.kind, ErrorKind::InvalidArgument);
    assert_eq!(err.rule_id(), "api.validation");
    unsafe { compiled.destroy(&mut out_alloc) };
}

#[test]
fn unclosed_quantifier_brace_always_uses_unmatched_delim_rule() {
    let mut out_alloc = StdAlloc;
    let mut scratch_alloc = StdAlloc;
    for pat in ["a{", "a{1", "a{1,", "a{1,2"] {
        let err = compile_into(
            pat,
            CompileLimits::default(),
            &mut Budget::new(10000),
            &mut out_alloc,
            &mut scratch_alloc,
        )
        .expect_err("must fail");
        assert_eq!(err.kind, ErrorKind::SyntaxError, "pat={pat}");
        assert_eq!(err.rule_id(), "syntax.unmatched-delim", "pat={pat}");
        assert_eq!(err.byte_offset, Some(1), "pat={pat}");
    }
}

#[test]
fn ffi_maps_api_validation_and_preserves_detailed_message() {
    let mut out_alloc = StdAlloc;
    let mut scratch_alloc = StdAlloc;
    let compiled = compile_into(
        "(a+)",
        CompileLimits::default(),
        &mut Budget::new(10000),
        &mut out_alloc,
        &mut scratch_alloc,
    )
    .expect("compile");
    let prog = compiled.as_ref();

    // キャプチャ非対応 Workspace で captures を呼ぶ:
    // Rust は api.validation、C23 FFI は capi.validation、詳細メッセージは同一。
    let mut ws_buf = alloc_ws_buf(prog, false);
    let ws = Workspace::from_buf(prog, false, &mut ws_buf).expect("ws init");
    let mut caps = [Capture::none(); 2];
    let rust_err =
        ken::captures(prog, ws, "aaa", &mut Budget::new(10000), &mut caps).expect_err("must fail");
    assert_eq!(rust_err.kind, ErrorKind::InvalidArgument);
    assert_eq!(rust_err.rule_id(), "api.validation");

    let c_prog = ken::ffi::KenProgram {
        insts: prog.insts.as_ptr(),
        inst_count: prog.insts.len() as u32,
        ranges: if prog.ranges.is_empty() {
            std::ptr::null()
        } else {
            prog.ranges.as_ptr()
        },
        range_count: prog.ranges.len() as u32,
        group_names: std::ptr::null(),
        group_name_count: 0,
        name_bytes: std::ptr::null(),
        name_bytes_len: 0,
        capture_count: prog.capture_count,
    };
    let input = ken::ffi::KenUtf8 {
        bytes: b"aaa".as_ptr(),
        len: 3,
    };
    let mut c_budget = Budget::new(10000);
    let mut c_err = KenCError {
        status: KenStatus::Match,
        rule_id: std::ptr::null(),
        message: std::ptr::null(),
        has_offset: false,
        byte_offset: 0,
    };
    let st = unsafe {
        ken::ffi::ken_captures(
            &c_prog,
            ws,
            input,
            &mut c_budget,
            caps.as_mut_ptr(),
            caps.len(),
            &mut c_err,
        )
    };
    assert_eq!(st, KenStatus::InvalidArgument);
    let c_rule = unsafe { CStr::from_ptr(c_err.rule_id) }
        .to_str()
        .expect("utf8 rule_id");
    let c_msg = unsafe { CStr::from_ptr(c_err.message) }
        .to_str()
        .expect("utf8 message");
    assert_eq!(c_rule, "capi.validation");
    assert_eq!(c_msg, rust_err.message());
    assert_eq!(c_msg, "workspace not initialized for captures");

    unsafe { compiled.destroy(&mut out_alloc) };
}

#[test]
#[should_panic(expected = "message must be valid UTF-8")]
fn ken_error_rejects_non_utf8_cstr() {
    let _ = KenError::new(ErrorKind::SyntaxError, c"syntax.group", None, c"\xff");
}
