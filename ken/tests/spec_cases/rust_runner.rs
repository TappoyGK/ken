//! Rust API 側の spec-cases 実行ランナー。

use ken::{
    Budget, Capture, Cursor, Workspace, captures, compile_into, find, full_match, group_index,
    is_match, validate_program, validate_utf8,
};

use crate::{
    ExpectedRow, SpecCase, StdAlloc, alloc_ws_buf, assert_error, format_captures,
    parse_limits_and_budget,
};

pub(crate) fn run_row(case: &SpecCase, row: &ExpectedRow) -> (u64, Option<String>) {
    let (limits, mut budget) = parse_limits_and_budget(&row.limits_spec);

    if row.op == "validate_utf8" {
        let bytes = case.input.as_deref().expect("input bytes");
        let msg = match validate_utf8(bytes, &mut budget) {
            Ok(_) => {
                assert_eq!(row.result, "Match", "{}: expected Match", case.id);
                None
            }
            Err(e) => Some(assert_error(case, row, e)),
        };
        return (budget.remaining, msg);
    }

    let pat_bytes = case.pattern.as_deref().expect("pattern bytes");
    let mut out_alloc = StdAlloc;
    let mut scratch_alloc = StdAlloc;

    let pat_str = match validate_utf8(pat_bytes, &mut Budget::new(1_000_000)) {
        Ok(s) => s,
        Err(e) => {
            let msg = assert_error(case, row, e);
            return (budget.remaining, Some(msg));
        }
    };

    let compiled = if row.op == "compile" {
        match compile_into(
            pat_str,
            limits,
            &mut budget,
            &mut out_alloc,
            &mut scratch_alloc,
        ) {
            Ok(p) => {
                validate_program(p.as_ref()).expect("compiled program must be valid");
                unsafe { p.destroy(&mut out_alloc) };
                assert_eq!(row.result, "Match", "{}: expected Match", case.id);
                return (budget.remaining, None);
            }
            Err(e) => {
                let msg = assert_error(case, row, e);
                return (budget.remaining, Some(msg));
            }
        }
    } else {
        let mut comp_budget = Budget::new(1_000_000);
        let p = compile_into(
            pat_str,
            limits,
            &mut comp_budget,
            &mut out_alloc,
            &mut scratch_alloc,
        )
        .unwrap_or_else(|e| panic!("{}: compile failed unexpectedly: {e:?}", case.id));
        validate_program(p.as_ref()).expect("compiled program must be valid");
        p
    };

    let prog = compiled.as_ref();

    if let Some(rest) = row.op.strip_prefix("group_index(\"")
        && let Some(name) = rest.strip_suffix("\")")
    {
        match group_index(prog, name) {
            Some(idx) => {
                assert_eq!(row.result, "Match", "{}", case.id);
                assert_eq!(idx.to_string(), row.value, "{}", case.id);
            }
            None => {
                assert_eq!(row.result, "NoMatch", "{}", case.id);
                assert_eq!(row.value, "none", "{}", case.id);
            }
        }
        unsafe { compiled.destroy(&mut out_alloc) };
        return (budget.remaining, None);
    }

    let input_bytes = case.input.as_deref().expect("input bytes");
    let input_str = std::str::from_utf8(input_bytes).expect("valid utf8 input");

    let with_caps = row.op == "captures" || (row.op == "iter" && prog.capture_count > 1);
    let mut ws_buf = alloc_ws_buf(prog, with_caps);
    let ws = Workspace::from_buf(prog, with_caps, &mut ws_buf).expect("ws init");

    let mut err_msg = None;
    match row.op.as_str() {
        "is_match" => match is_match(prog, ws, input_str, &mut budget) {
            Ok(true) => assert_eq!(row.result, "Match", "{}", case.id),
            Ok(false) => assert_eq!(row.result, "NoMatch", "{}", case.id),
            Err(e) => err_msg = Some(assert_error(case, row, e)),
        },
        "full_match" => match full_match(prog, ws, input_str, &mut budget) {
            Ok(true) => assert_eq!(row.result, "Match", "{}", case.id),
            Ok(false) => assert_eq!(row.result, "NoMatch", "{}", case.id),
            Err(e) => err_msg = Some(assert_error(case, row, e)),
        },
        "find" => match find(prog, ws, input_str, &mut budget) {
            Ok(Some(sp)) => {
                assert_eq!(row.result, "Match", "{}", case.id);
                assert_eq!(
                    format!("[{}, {})", sp.begin, sp.end),
                    row.value,
                    "{}",
                    case.id
                );
            }
            Ok(None) => assert_eq!(row.result, "NoMatch", "{}", case.id),
            Err(e) => err_msg = Some(assert_error(case, row, e)),
        },
        "captures" => {
            let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];
            match captures(prog, ws, input_str, &mut budget, &mut caps) {
                Ok(true) => {
                    assert_eq!(row.result, "Match", "{}", case.id);
                    assert_eq!(format_captures(&caps), row.value, "{}", case.id);
                }
                Ok(false) => assert_eq!(row.result, "NoMatch", "{}", case.id),
                Err(e) => err_msg = Some(assert_error(case, row, e)),
            }
        }
        "iter" => {
            let mut cursor = Cursor::new(prog, input_str);
            let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];
            let mut spans = Vec::new();
            loop {
                match cursor.next(ws, &mut budget, &mut caps) {
                    Ok(true) => {
                        spans.push(format!("[{}, {})", caps[0].span.begin, caps[0].span.end))
                    }
                    Ok(false) => break,
                    Err(e) => {
                        let msg = assert_error(case, row, e);
                        unsafe { compiled.destroy(&mut out_alloc) };
                        return (budget.remaining, Some(msg));
                    }
                }
            }
            if spans.is_empty() {
                assert_eq!(row.result, "NoMatch", "{}", case.id);
            } else {
                assert_eq!(row.result, "Match", "{}", case.id);
                assert_eq!(spans.join(", "), row.value, "{}", case.id);
            }
        }
        other => panic!("{}: unknown op {other}", case.id),
    }

    unsafe { compiled.destroy(&mut out_alloc) };
    (budget.remaining, err_msg)
}
