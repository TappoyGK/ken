//! `docs/spec-cases.md` および `docs/spec-cases/*.md` の自動検証テスト。

use std::alloc::{Layout, alloc, dealloc};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use ken::{
    Allocator, Budget, Capture, CompileLimits, Cursor, ErrorKind, KenError, ProgramRef, Workspace,
    captures, compile_into, find, full_match, group_index, is_match, validate_program,
    validate_utf8,
};

struct StdAlloc;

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

struct ExpectedRow {
    op: String,
    limits_spec: String,
    result: String,
    value: String,
}

struct SpecCase {
    id: String,
    main_rule: String,
    expected_rule: Option<String>,
    pattern: Option<Vec<u8>>,
    input: Option<Vec<u8>>,
    rows: Vec<ExpectedRow>,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect_spec_rules() -> HashSet<String> {
    let mut rules = HashSet::new();
    for rel in ["docs/spec.md", "docs/program-format.md", "docs/api.md"] {
        let text = fs::read_to_string(repo_root().join(rel)).expect("read spec doc");
        for line in text.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("**[")
                && let Some(end) = rest.find("]**")
            {
                rules.insert(rest[..end].to_string());
            }
        }
    }
    rules
}

fn parse_hex_bytes(s: &str) -> Vec<u8> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(clean.len().is_multiple_of(2), "odd hex length: {s}");
    (0..clean.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&clean[i..i + 2], 16).expect("valid hex byte"))
        .collect()
}

fn parse_index_table(md: &str) -> Vec<(String, String, usize)> {
    let mut entries = Vec::new();
    let mut in_section = false;
    for line in md.lines() {
        if line.starts_with("## 分類と件数") {
            in_section = true;
            continue;
        }
        if in_section && line.starts_with("## ") {
            break;
        }
        if in_section && line.starts_with('|') {
            let cols: Vec<&str> = line.split('|').map(|s| s.trim()).collect();
            if cols.len() >= 5 && cols[1] != "分野" && !cols[1].starts_with("---") {
                // [utf8.md](spec-cases/utf8.md) -> spec-cases/utf8.md
                let file_col = cols[2];
                let start = file_col.find('(').expect("link start") + 1;
                let end = file_col.find(')').expect("link end");
                let rel_path = file_col[start..end].to_string();
                let prefix = cols[3].trim_matches('`').to_string();
                let count: usize = cols[4].parse().expect("valid count");
                entries.push((rel_path, prefix, count));
            }
        }
    }
    entries
}

fn extract_rule_id(line: &str, prefix: &str) -> Option<String> {
    let rest = line.strip_prefix(prefix)?;
    let trimmed = rest.trim().trim_matches('`');
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?;
    Some(inner.to_string())
}

fn parse_cases_file(text: &str) -> Vec<SpecCase> {
    let lines: Vec<&str> = text.lines().collect();
    let mut cases = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        if let Some(heading) = lines[i].strip_prefix("### ") {
            let id = heading
                .split_whitespace()
                .next()
                .expect("case id")
                .to_string();
            i += 1;

            let mut main_rule = None;
            let mut expected_rule = None;
            let mut pattern = None;
            let mut input = None;
            let mut rows = Vec::new();

            while i < lines.len() && !lines[i].starts_with("### ") {
                let line = lines[i];
                if let Some(r) = extract_rule_id(line, "主根拠：") {
                    main_rule = Some(r);
                    i += 1;
                } else if let Some(r) = extract_rule_id(line, "期待規則：") {
                    expected_rule = Some(r);
                    i += 1;
                } else if line == "**パターン：**"
                    || line == "**パターン（16進数）：**"
                    || line == "**入力：**"
                    || line == "**入力（16進数）：**"
                {
                    let label = line;
                    i += 1;
                    while i < lines.len() && lines[i].trim().is_empty() {
                        i += 1;
                    }
                    assert!(
                        i < lines.len() && lines[i].starts_with("```"),
                        "{id}: expected code block after {label}"
                    );
                    i += 1;
                    let mut buf = String::new();
                    let mut first = true;
                    while i < lines.len() && !lines[i].starts_with("```") {
                        if !first {
                            buf.push('\n');
                        }
                        buf.push_str(lines[i]);
                        first = false;
                        i += 1;
                    }
                    assert!(i < lines.len(), "{id}: unclosed code block");
                    i += 1; // 閉じ ``` を消費
                    match label {
                        "**パターン：**" => pattern = Some(buf.into_bytes()),
                        "**パターン（16進数）：**" => {
                            pattern = Some(parse_hex_bytes(&buf))
                        }
                        "**入力：**" => input = Some(buf.into_bytes()),
                        "**入力（16進数）：**" => input = Some(parse_hex_bytes(&buf)),
                        _ => unreachable!(),
                    }
                } else if line == "**期待結果：**" {
                    i += 1;
                    while i < lines.len() && lines[i].trim().is_empty() {
                        i += 1;
                    }
                    while i < lines.len() && lines[i].starts_with('|') {
                        let cols: Vec<&str> = lines[i].split('|').map(|s| s.trim()).collect();
                        if cols.len() >= 5 && cols[1] != "操作" && !cols[1].starts_with("---") {
                            rows.push(ExpectedRow {
                                op: cols[1].trim_matches('`').to_string(),
                                limits_spec: cols[2].trim_matches('`').to_string(),
                                result: cols[3].trim_matches('`').to_string(),
                                value: cols[4].trim_matches('`').to_string(),
                            });
                        }
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }

            cases.push(SpecCase {
                id,
                main_rule: main_rule.expect("main_rule present"),
                expected_rule,
                pattern,
                input,
                rows,
            });
        } else {
            i += 1;
        }
    }

    cases
}

fn parse_limits_and_budget(spec: &str) -> (CompileLimits, Budget) {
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

fn assert_error(case: &SpecCase, row: &ExpectedRow, err: KenError) {
    let expected_kind = match row.result.as_str() {
        "SyntaxError" => ErrorKind::SyntaxError,
        "InvalidUtf8" => ErrorKind::InvalidUtf8,
        "LimitExceeded" => ErrorKind::LimitExceeded,
        "BudgetExceeded" => ErrorKind::BudgetExceeded,
        "OutOfMemory" => ErrorKind::OutOfMemory,
        "InvalidArgument" => ErrorKind::InvalidArgument,
        other => panic!("{}: unexpected error result {other}", case.id),
    };
    assert_eq!(err.kind, expected_kind, "{}: error kind mismatch", case.id);
    if let Some(ref exp_rule) = case.expected_rule {
        assert_eq!(err.rule_id, exp_rule, "{}: rule_id mismatch", case.id);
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
}

fn alloc_ws_buf(prog: ProgramRef<'_>, with_captures: bool) -> Vec<u8> {
    let size = Workspace::required_bytes(prog, with_captures).expect("ws size");
    let align = Workspace::required_align();
    let mut buf = vec![0u8; size + align];
    let offset = (align - (buf.as_ptr() as usize % align)) % align;
    buf.split_off(offset)
}

fn format_captures(caps: &[Capture]) -> String {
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
                run_row(case, row);
            }
        }
    }
}

fn run_row(case: &SpecCase, row: &ExpectedRow) {
    let (limits, mut budget) = parse_limits_and_budget(&row.limits_spec);

    if row.op == "validate_utf8" {
        let bytes = case.input.as_deref().expect("input bytes");
        match validate_utf8(bytes, &mut budget) {
            Ok(_) => assert_eq!(row.result, "Match", "{}: expected Match", case.id),
            Err(e) => assert_error(case, row, e),
        }
        return;
    }

    let pat_bytes = case.pattern.as_deref().expect("pattern bytes");
    let mut out_alloc = StdAlloc;
    let mut scratch_alloc = StdAlloc;

    let pat_str = match validate_utf8(pat_bytes, &mut Budget::new(1_000_000)) {
        Ok(s) => s,
        Err(e) => {
            assert_error(case, row, e);
            return;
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
                return;
            }
            Err(e) => {
                assert_error(case, row, e);
                return;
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
        return;
    }

    let input_bytes = case.input.as_deref().expect("input bytes");
    let input_str = std::str::from_utf8(input_bytes).expect("valid utf8 input");

    let with_caps = row.op == "captures" || (row.op == "iter" && prog.capture_count > 1);
    let mut ws_buf = alloc_ws_buf(prog, with_caps);
    let ws = Workspace::from_buf(prog, with_caps, &mut ws_buf).expect("ws init");

    match row.op.as_str() {
        "is_match" => match is_match(prog, ws, input_str, &mut budget) {
            Ok(true) => assert_eq!(row.result, "Match", "{}", case.id),
            Ok(false) => assert_eq!(row.result, "NoMatch", "{}", case.id),
            Err(e) => assert_error(case, row, e),
        },
        "full_match" => match full_match(prog, ws, input_str, &mut budget) {
            Ok(true) => assert_eq!(row.result, "Match", "{}", case.id),
            Ok(false) => assert_eq!(row.result, "NoMatch", "{}", case.id),
            Err(e) => assert_error(case, row, e),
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
            Err(e) => assert_error(case, row, e),
        },
        "captures" => {
            let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];
            match captures(prog, ws, input_str, &mut budget, &mut caps) {
                Ok(true) => {
                    assert_eq!(row.result, "Match", "{}", case.id);
                    assert_eq!(format_captures(&caps), row.value, "{}", case.id);
                }
                Ok(false) => assert_eq!(row.result, "NoMatch", "{}", case.id),
                Err(e) => assert_error(case, row, e),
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
                        assert_error(case, row, e);
                        unsafe { compiled.destroy(&mut out_alloc) };
                        return;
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
    assert_eq!(err.rule_id, "capi.validation");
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
        assert_eq!(err.rule_id, "syntax.unmatched-delim", "pat={pat}");
        assert_eq!(err.byte_offset, Some(1), "pat={pat}");
    }
}
