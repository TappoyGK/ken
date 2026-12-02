//! 仕様例集の全結果を書き出し、別ビルド・別プロセス・プラットフォーム間の一致を検証する。

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use ken::{
    Budget, Capture, Cursor, ErrorKind, KenError, Workspace, captures, compile_into, find,
    full_match, group_index, is_match, validate_program, validate_utf8,
};

use crate::parser::{parse_cases_file, parse_index_table, repo_root};
use crate::{
    ExpectedRow, SpecCase, StdAlloc, alloc_ws_buf, format_captures, parse_limits_and_budget,
};

fn format_err(err: KenError) -> (String, String, String) {
    let kind = match err.kind {
        ErrorKind::SyntaxError => "SyntaxError",
        ErrorKind::InvalidUtf8 => "InvalidUtf8",
        ErrorKind::LimitExceeded => "LimitExceeded",
        ErrorKind::BudgetExceeded => "BudgetExceeded",
        ErrorKind::OutOfMemory => "OutOfMemory",
        ErrorKind::InvalidArgument => "InvalidArgument",
    };
    let offset = match err.byte_offset {
        Some(off) => off.to_string(),
        None => "none".to_string(),
    };
    (kind.to_string(), err.rule_id().to_string(), offset)
}

fn snapshot_row(case: &SpecCase, row: &ExpectedRow) -> String {
    let (limits, mut budget) = parse_limits_and_budget(&row.limits_spec);

    let err_line = |err: KenError, rem: u64| {
        let (kind, rule, offset) = format_err(err);
        format!(
            "{} | {} | {} | result={} | rule={} | offset={} | remaining={}",
            case.id, row.op, row.limits_spec, kind, rule, offset, rem
        )
    };
    let ok_line = |result: &str, value: &str, rem: u64| {
        format!(
            "{} | {} | {} | result={} | value={} | remaining={}",
            case.id, row.op, row.limits_spec, result, value, rem
        )
    };

    if row.op == "validate_utf8" {
        let bytes = case.input.as_deref().expect("input bytes");
        return match validate_utf8(bytes, &mut budget) {
            Ok(_) => ok_line("Match", "-", budget.remaining),
            Err(e) => err_line(e, budget.remaining),
        };
    }

    let pat_bytes = case.pattern.as_deref().expect("pattern bytes");
    let mut out_alloc = StdAlloc;
    let mut scratch_alloc = StdAlloc;

    let pat_str = match validate_utf8(pat_bytes, &mut Budget::new(1_000_000)) {
        Ok(s) => s,
        Err(e) => return err_line(e, budget.remaining),
    };

    let compiled = if row.op == "compile" {
        return match compile_into(
            pat_str,
            limits,
            &mut budget,
            &mut out_alloc,
            &mut scratch_alloc,
        ) {
            Ok(p) => {
                validate_program(p.as_ref()).expect("compiled program must be valid");
                unsafe { p.destroy(&mut out_alloc) };
                ok_line("Match", "-", budget.remaining)
            }
            Err(e) => err_line(e, budget.remaining),
        };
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
        let line = match group_index(prog, name) {
            Some(idx) => ok_line("Match", &idx.to_string(), budget.remaining),
            None => ok_line("NoMatch", "none", budget.remaining),
        };
        unsafe { compiled.destroy(&mut out_alloc) };
        return line;
    }

    let input_bytes = case.input.as_deref().expect("input bytes");
    let input_str = std::str::from_utf8(input_bytes).expect("valid utf8 input");

    let with_caps = row.op == "captures" || (row.op == "iter" && prog.capture_count > 1);
    let mut ws_buf = alloc_ws_buf(prog, with_caps);
    let ws = Workspace::from_buf(prog, with_caps, &mut ws_buf).expect("ws init");

    let line = match row.op.as_str() {
        "is_match" => match is_match(prog, ws, input_str, &mut budget) {
            Ok(true) => ok_line("Match", "-", budget.remaining),
            Ok(false) => ok_line("NoMatch", "-", budget.remaining),
            Err(e) => err_line(e, budget.remaining),
        },
        "full_match" => match full_match(prog, ws, input_str, &mut budget) {
            Ok(true) => ok_line("Match", "-", budget.remaining),
            Ok(false) => ok_line("NoMatch", "-", budget.remaining),
            Err(e) => err_line(e, budget.remaining),
        },
        "find" => match find(prog, ws, input_str, &mut budget) {
            Ok(Some(sp)) => ok_line(
                "Match",
                &format!("[{}, {})", sp.begin, sp.end),
                budget.remaining,
            ),
            Ok(None) => ok_line("NoMatch", "-", budget.remaining),
            Err(e) => err_line(e, budget.remaining),
        },
        "captures" => {
            let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];
            match captures(prog, ws, input_str, &mut budget, &mut caps) {
                Ok(true) => ok_line("Match", &format_captures(&caps), budget.remaining),
                Ok(false) => ok_line("NoMatch", "-", budget.remaining),
                Err(e) => err_line(e, budget.remaining),
            }
        }
        "iter" => {
            let mut cursor = Cursor::new(prog, input_str);
            let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];
            let mut spans = Vec::new();
            let mut err_out = None;
            loop {
                match cursor.next(ws, &mut budget, &mut caps) {
                    Ok(true) => {
                        spans.push(format!("[{}, {})", caps[0].span.begin, caps[0].span.end))
                    }
                    Ok(false) => break,
                    Err(e) => {
                        err_out = Some(e);
                        break;
                    }
                }
            }
            if let Some(e) = err_out {
                err_line(e, budget.remaining)
            } else if spans.is_empty() {
                ok_line("NoMatch", "-", budget.remaining)
            } else {
                ok_line("Match", &spans.join(", "), budget.remaining)
            }
        }
        other => panic!("{}: unknown op {other}", case.id),
    };

    unsafe { compiled.destroy(&mut out_alloc) };
    line
}

fn snapshot() -> String {
    let mut out = String::new();
    let index_md = fs::read_to_string(repo_root().join("docs/spec-cases.md")).expect("read index");
    let index_entries = parse_index_table(&index_md);
    assert!(!index_entries.is_empty(), "index table must not be empty");

    let mut case_count = 0usize;
    for (rel_path, _prefix, expected_count) in index_entries {
        let full_path = repo_root().join("docs").join(&rel_path);
        let text = fs::read_to_string(&full_path).expect("read spec-cases file");
        let cases = parse_cases_file(&text);
        assert_eq!(cases.len(), expected_count, "count mismatch in {rel_path}");

        for case in &cases {
            for row in &case.rows {
                writeln!(out, "{}", snapshot_row(case, row)).unwrap();
            }
            case_count += 1;
        }
    }
    assert!(case_count > 0);
    writeln!(out, "spec-cases={case_count}").unwrap();
    out
}

#[test]
#[ignore = "check-determinism.sh と別プロセス比較から出力先を指定して実行する"]
fn write_snapshot() {
    let path = std::env::var_os("KEN_DETERMINISM_OUTPUT").expect("KEN_DETERMINISM_OUTPUT");
    fs::write(path, snapshot()).unwrap();
}

#[test]
fn separate_processes_produce_identical_results() {
    let directory = std::env::temp_dir().join(format!("ken-determinism-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());

    let mut previous = None;
    for n in 0..3 {
        let path = directory.join(format!("{n}.txt"));
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "determinism::write_snapshot", "--ignored"])
            .env("KEN_DETERMINISM_OUTPUT", &path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let bytes = fs::read(path).unwrap();
        assert!(!bytes.is_empty());
        if let Some(prev) = &previous {
            assert_eq!(&bytes, prev, "process {n}");
        }
        previous = Some(bytes);
    }
}
