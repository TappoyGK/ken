//! C23 FFI 側の spec-cases 実行ランナー。

use std::alloc::{Layout, alloc, dealloc};
use std::ffi::c_void;

use ken::ffi::{
    KenAllocator, KenCError, KenCompiledProgram, KenCursor, KenProgram, KenStatus, KenUtf8,
    ken_captures, ken_compile, ken_compiled_program_destroy, ken_cursor_init, ken_cursor_next,
    ken_find, ken_full_match, ken_group_index, ken_is_match, ken_program_validate,
    ken_utf8_validate, ken_workspace_align, ken_workspace_init, ken_workspace_size,
};
use ken::{Budget, Capture, Span, Workspace};

use crate::{ExpectedRow, SpecCase, assert_c_error, format_captures, parse_limits_and_budget};

unsafe extern "C" fn c_std_alloc(_ctx: *mut c_void, size: usize, align: usize) -> *mut u8 {
    if size == 0 {
        return std::ptr::null_mut();
    }
    let layout = Layout::from_size_align(size, align).expect("valid layout");
    unsafe { alloc(layout) }
}

unsafe extern "C" fn c_std_dealloc(_ctx: *mut c_void, ptr: *mut u8, size: usize, align: usize) {
    if size == 0 || ptr.is_null() {
        return;
    }
    let layout = Layout::from_size_align(size, align).expect("valid layout");
    unsafe { dealloc(ptr, layout) }
}

fn c_allocator() -> KenAllocator {
    KenAllocator {
        ctx: std::ptr::null_mut(),
        alloc: Some(c_std_alloc),
        dealloc: Some(c_std_dealloc),
    }
}

pub(crate) fn run_row_c_ffi(case: &SpecCase, row: &ExpectedRow) -> (u64, Option<String>) {
    let (limits, mut budget) = parse_limits_and_budget(&row.limits_spec);
    let mut err = KenCError {
        status: KenStatus::Match,
        rule_id: std::ptr::null(),
        message: std::ptr::null(),
        has_offset: false,
        byte_offset: 0,
    };

    if row.op == "validate_utf8" {
        let bytes = case.input.as_deref().expect("input bytes");
        let mut out_u = KenUtf8 {
            bytes: std::ptr::null(),
            len: 0,
        };
        let st = unsafe {
            ken_utf8_validate(
                bytes.as_ptr(),
                bytes.len(),
                &mut budget,
                &mut out_u,
                &mut err,
            )
        };
        let msg = if st == KenStatus::Match {
            assert_eq!(row.result, "Match", "{}: C expected Match", case.id);
            None
        } else {
            Some(assert_c_error(case, row, st, err))
        };
        return (budget.remaining, msg);
    }

    let pat_bytes = case.pattern.as_deref().expect("pattern bytes");
    let mut pat_u = KenUtf8 {
        bytes: std::ptr::null(),
        len: 0,
    };
    let mut pat_budget = Budget::new(1_000_000);
    let pst = unsafe {
        ken_utf8_validate(
            pat_bytes.as_ptr(),
            pat_bytes.len(),
            &mut pat_budget,
            &mut pat_u,
            &mut err,
        )
    };
    if pst != KenStatus::Match {
        let msg = assert_c_error(case, row, pst, err);
        return (budget.remaining, Some(msg));
    }

    let alloc = c_allocator();
    let mut compiled = KenCompiledProgram {
        program: KenProgram {
            insts: std::ptr::null(),
            inst_count: 0,
            ranges: std::ptr::null(),
            range_count: 0,
            group_names: std::ptr::null(),
            group_name_count: 0,
            name_bytes: std::ptr::null(),
            name_bytes_len: 0,
            capture_count: 0,
        },
        block: std::ptr::null_mut(),
        block_size: 0,
        block_align: 0,
    };

    if row.op == "compile" {
        let st = unsafe {
            ken_compile(
                pat_u,
                limits,
                &mut budget,
                &alloc,
                &alloc,
                &mut compiled,
                &mut err,
            )
        };
        let msg = if st == KenStatus::Match {
            let vst = unsafe { ken_program_validate(&compiled.program, &mut err) };
            assert_eq!(
                vst,
                KenStatus::Match,
                "{}: C compiled program invalid",
                case.id
            );
            unsafe { ken_compiled_program_destroy(&mut compiled, &alloc) };
            assert_eq!(row.result, "Match", "{}: C expected Match", case.id);
            None
        } else {
            Some(assert_c_error(case, row, st, err))
        };
        return (budget.remaining, msg);
    }

    let mut comp_budget = Budget::new(1_000_000);
    let cst = unsafe {
        ken_compile(
            pat_u,
            limits,
            &mut comp_budget,
            &alloc,
            &alloc,
            &mut compiled,
            &mut err,
        )
    };
    assert_eq!(cst, KenStatus::Match, "{}: C compile failed", case.id);
    let vst = unsafe { ken_program_validate(&compiled.program, &mut err) };
    assert_eq!(
        vst,
        KenStatus::Match,
        "{}: C program validate failed",
        case.id
    );

    if let Some(rest) = row.op.strip_prefix("group_index(\"")
        && let Some(name) = rest.strip_suffix("\")")
    {
        let mut idx: u16 = 0;
        let found =
            unsafe { ken_group_index(&compiled.program, name.as_ptr(), name.len(), &mut idx) };
        if found {
            assert_eq!(row.result, "Match", "{} C", case.id);
            assert_eq!(idx.to_string(), row.value, "{} C", case.id);
        } else {
            assert_eq!(row.result, "NoMatch", "{} C", case.id);
            assert_eq!(row.value, "none", "{} C", case.id);
        }
        unsafe { ken_compiled_program_destroy(&mut compiled, &alloc) };
        return (budget.remaining, None);
    }

    let input_bytes = case.input.as_deref().expect("input bytes");
    let input_u = KenUtf8 {
        bytes: input_bytes.as_ptr(),
        len: input_bytes.len(),
    };

    let with_caps =
        row.op == "captures" || (row.op == "iter" && compiled.program.capture_count > 1);
    let ws_size = unsafe { ken_workspace_size(&compiled.program, with_caps) };
    let ws_align = ken_workspace_align();
    let mut raw_buf = vec![0u8; ws_size + ws_align];
    let offset = (ws_align - (raw_buf.as_ptr() as usize % ws_align)) % ws_align;
    let ws_slice = &mut raw_buf[offset..offset + ws_size];
    let mut ws: *mut Workspace = std::ptr::null_mut();
    let wst = unsafe {
        ken_workspace_init(
            &compiled.program,
            with_caps,
            ws_slice.as_mut_ptr().cast::<c_void>(),
            ws_slice.len(),
            &mut ws,
            &mut err,
        )
    };
    assert_eq!(wst, KenStatus::Match, "{}: C ws init failed", case.id);

    let mut err_msg = None;
    match row.op.as_str() {
        "is_match" => {
            let st = unsafe { ken_is_match(&compiled.program, ws, input_u, &mut budget, &mut err) };
            match st {
                KenStatus::Match => assert_eq!(row.result, "Match", "{} C", case.id),
                KenStatus::NoMatch => assert_eq!(row.result, "NoMatch", "{} C", case.id),
                _ => err_msg = Some(assert_c_error(case, row, st, err)),
            }
        }
        "full_match" => {
            let st =
                unsafe { ken_full_match(&compiled.program, ws, input_u, &mut budget, &mut err) };
            match st {
                KenStatus::Match => assert_eq!(row.result, "Match", "{} C", case.id),
                KenStatus::NoMatch => assert_eq!(row.result, "NoMatch", "{} C", case.id),
                _ => err_msg = Some(assert_c_error(case, row, st, err)),
            }
        }
        "find" => {
            let mut sp = Span { begin: 0, end: 0 };
            let st = unsafe {
                ken_find(
                    &compiled.program,
                    ws,
                    input_u,
                    &mut budget,
                    &mut sp,
                    &mut err,
                )
            };
            match st {
                KenStatus::Match => {
                    assert_eq!(row.result, "Match", "{} C", case.id);
                    assert_eq!(
                        format!("[{}, {})", sp.begin, sp.end),
                        row.value,
                        "{} C",
                        case.id
                    );
                }
                KenStatus::NoMatch => assert_eq!(row.result, "NoMatch", "{} C", case.id),
                _ => err_msg = Some(assert_c_error(case, row, st, err)),
            }
        }
        "captures" => {
            let mut caps = vec![Capture::none(); usize::from(compiled.program.capture_count)];
            let st = unsafe {
                ken_captures(
                    &compiled.program,
                    ws,
                    input_u,
                    &mut budget,
                    caps.as_mut_ptr(),
                    caps.len(),
                    &mut err,
                )
            };
            match st {
                KenStatus::Match => {
                    assert_eq!(row.result, "Match", "{} C", case.id);
                    assert_eq!(format_captures(&caps), row.value, "{} C", case.id);
                }
                KenStatus::NoMatch => assert_eq!(row.result, "NoMatch", "{} C", case.id),
                _ => err_msg = Some(assert_c_error(case, row, st, err)),
            }
        }
        "iter" => {
            let mut cursor = KenCursor {
                prog: std::ptr::null(),
                input: KenUtf8 {
                    bytes: std::ptr::null(),
                    len: 0,
                },
                pos: 0,
                done: false,
            };
            unsafe { ken_cursor_init(&mut cursor, &compiled.program, input_u) };
            let mut caps = vec![Capture::none(); usize::from(compiled.program.capture_count)];
            let mut spans = Vec::new();
            loop {
                let st = unsafe {
                    ken_cursor_next(
                        &mut cursor,
                        ws,
                        &mut budget,
                        caps.as_mut_ptr(),
                        caps.len(),
                        &mut err,
                    )
                };
                match st {
                    KenStatus::Match => {
                        spans.push(format!("[{}, {})", caps[0].span.begin, caps[0].span.end))
                    }
                    KenStatus::NoMatch => break,
                    _ => {
                        let msg = assert_c_error(case, row, st, err);
                        unsafe { ken_compiled_program_destroy(&mut compiled, &alloc) };
                        return (budget.remaining, Some(msg));
                    }
                }
            }
            if spans.is_empty() {
                assert_eq!(row.result, "NoMatch", "{} C", case.id);
            } else {
                assert_eq!(row.result, "Match", "{} C", case.id);
                assert_eq!(spans.join(", "), row.value, "{} C", case.id);
            }
        }
        other => panic!("{}: unknown op {other}", case.id),
    }

    unsafe { ken_compiled_program_destroy(&mut compiled, &alloc) };
    (budget.remaining, err_msg)
}
