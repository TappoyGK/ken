//! 仕様例集のコンパイル可能なパターンを使う全検索・名前解決行について、
//! `compile_into` → `write_c_static` → C23 静的埋め込み → `clang -std=c23` リンク実行による
//! 往復検証（結果・キャプチャ・反復・名前解決・残り予算・詳細診断の一致）を行う。

use std::alloc::{Layout, alloc, dealloc};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use ken::{
    Allocator, Budget, Capture, CompileLimits, Cursor, ErrorKind, KenError, ProgramRef, Workspace,
    captures, compile_into, find, full_match, group_index, is_match, validate_program,
    validate_utf8, write_c_static,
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
}

struct SpecCase {
    id: String,
    pattern: Option<Vec<u8>>,
    input: Option<Vec<u8>>,
    rows: Vec<ExpectedRow>,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn parse_index_paths(md: &str) -> Vec<String> {
    let mut paths = Vec::new();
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
                let file_col = cols[2];
                let start = file_col.find('(').expect("link start") + 1;
                let end = file_col.find(')').expect("link end");
                paths.push(file_col[start..end].to_string());
            }
        }
    }
    paths
}

fn parse_hex_bytes(s: &str) -> Vec<u8> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(clean.len().is_multiple_of(2), "odd hex length: {s}");
    (0..clean.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&clean[i..i + 2], 16).expect("valid hex byte"))
        .collect()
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
            let mut pattern = None;
            let mut input = None;
            let mut rows = Vec::new();
            while i < lines.len() && !lines[i].starts_with("### ") {
                let line = lines[i];
                if line == "**パターン：**"
                    || line == "**パターン（16進数）：**"
                    || line == "**入力：**"
                    || line == "**入力（16進数）：**"
                {
                    let label = line;
                    i += 1;
                    while i < lines.len() && lines[i].trim().is_empty() {
                        i += 1;
                    }
                    assert!(i < lines.len() && lines[i].starts_with("```"));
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
                    i += 1;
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
        if let Some((k, v)) = part.trim().split_once('=') {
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

fn alloc_ws_buf(prog: ProgramRef<'_>, with_captures: bool) -> Vec<u8> {
    let size = Workspace::required_bytes(prog, with_captures).expect("ws size");
    let align = Workspace::required_align();
    let mut buf = vec![0u8; size + align];
    let offset = (align - (buf.as_ptr() as usize % align)) % align;
    buf.split_off(offset)
}

fn c_status_name(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::SyntaxError => "KEN_STATUS_SYNTAX_ERROR",
        ErrorKind::InvalidUtf8 => "KEN_STATUS_INVALID_UTF8",
        ErrorKind::LimitExceeded => "KEN_STATUS_LIMIT_EXCEEDED",
        ErrorKind::BudgetExceeded => "KEN_STATUS_BUDGET_EXCEEDED",
        ErrorKind::OutOfMemory => "KEN_STATUS_OUT_OF_MEMORY",
        ErrorKind::InvalidArgument => "KEN_STATUS_INVALID_ARGUMENT",
    }
}

fn c_escape_str(s: &str) -> String {
    let mut out = String::from("\"");
    for b in s.bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7E => out.push(b as char),
            _ => write!(out, "\\x{b:02x}").unwrap(),
        }
    }
    out.push('"');
    out
}

fn emit_c_bytes_decl(out: &mut String, name: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        writeln!(out, "    KenUtf8 {name} = {{ NULL, 0 }};").unwrap();
        return;
    }
    write!(out, "    static const uint8_t {name}_raw[] = {{").unwrap();
    for b in bytes {
        write!(out, " 0x{b:02X}U,").unwrap();
    }
    writeln!(out, " }};").unwrap();
    writeln!(
        out,
        "    KenUtf8 {name} = {{ {name}_raw, {}U }};",
        bytes.len()
    )
    .unwrap();
}

fn emit_c_error_assert(out: &mut String, err: KenError) {
    let c_rule = if err.rule_id() == "api.validation" {
        "capi.validation"
    } else {
        err.rule_id()
    };
    writeln!(out, "    assert(st == {});", c_status_name(err.kind)).unwrap();
    writeln!(
        out,
        "    assert(err.status == {});",
        c_status_name(err.kind)
    )
    .unwrap();
    writeln!(
        out,
        "    assert(strcmp(err.rule_id, {}) == 0);",
        c_escape_str(c_rule)
    )
    .unwrap();
    writeln!(
        out,
        "    assert(strcmp(err.message, {}) == 0);",
        c_escape_str(err.message())
    )
    .unwrap();
}

#[test]
fn c_static_roundtrip_all_spec_cases() {
    let root = repo_root();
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

    let index_md = fs::read_to_string(root.join("docs/spec-cases.md")).expect("read index");
    let rel_paths = parse_index_paths(&index_md);

    let mut c_defs = String::new();
    let mut c_body = String::new();
    let mut pat_idx = 0usize;
    let mut row_count = 0usize;

    for rel_path in rel_paths {
        let text = fs::read_to_string(root.join("docs").join(&rel_path)).expect("read case file");
        let cases = parse_cases_file(&text);
        for case in &cases {
            let Some(pat_bytes) = case.pattern.as_deref() else {
                continue;
            };
            let Ok(pat_str) = validate_utf8(pat_bytes, &mut Budget::new(1_000_000)) else {
                continue;
            };

            for row in &case.rows {
                if row.op == "validate_utf8" {
                    continue;
                }
                if row.op == "compile" && row.result != "Match" {
                    continue;
                }

                let (limits, mut budget) = parse_limits_and_budget(&row.limits_spec);
                let mut out_alloc = StdAlloc;
                let mut scratch_alloc = StdAlloc;
                let mut comp_budget = Budget::new(1_000_000);
                let compiled = compile_into(
                    pat_str,
                    limits,
                    &mut comp_budget,
                    &mut out_alloc,
                    &mut scratch_alloc,
                )
                .unwrap_or_else(|e| panic!("{}: compile failed: {e:?}", case.id));
                let prog = compiled.as_ref();
                validate_program(prog).expect("valid compiled program");

                let ident = format!("pat_{pat_idx}");
                pat_idx += 1;
                write_c_static(prog, &ident, &mut c_defs).expect("write_c_static must succeed");
                c_defs.push('\n');

                writeln!(c_body, "  {{ /* {} ({}) */", case.id, row.op).unwrap();
                writeln!(c_body, "    KenError err = {{0}};").unwrap();
                writeln!(
                    c_body,
                    "    assert(ken_program_validate(&{ident}, &err) == KEN_STATUS_MATCH);"
                )
                .unwrap();

                if row.op == "compile" {
                    writeln!(c_body, "  }}").unwrap();
                    unsafe { compiled.destroy(&mut out_alloc) };
                    continue;
                }

                row_count += 1;

                if let Some(rest) = row.op.strip_prefix("group_index(\"")
                    && let Some(name) = rest.strip_suffix("\")")
                {
                    let expected = group_index(prog, name);
                    writeln!(c_body, "    uint16_t idx = 0;").unwrap();
                    writeln!(
                        c_body,
                        "    bool found = ken_group_index(&{ident}, (const uint8_t*){}, {}U, &idx);",
                        c_escape_str(name),
                        name.len()
                    )
                    .unwrap();
                    match expected {
                        Some(g) => {
                            writeln!(c_body, "    assert(found == true);").unwrap();
                            writeln!(c_body, "    assert(idx == {g}U);").unwrap();
                        }
                        None => {
                            writeln!(c_body, "    assert(found == false);").unwrap();
                        }
                    }
                    writeln!(c_body, "  }}").unwrap();
                    unsafe { compiled.destroy(&mut out_alloc) };
                    continue;
                }

                let input_bytes = case.input.as_deref().expect("input bytes");
                let input_str = std::str::from_utf8(input_bytes).expect("valid utf8 input");
                let with_caps =
                    row.op == "captures" || (row.op == "iter" && prog.capture_count > 1);
                let mut ws_buf = alloc_ws_buf(prog, with_caps);
                let ws = Workspace::from_buf(prog, with_caps, &mut ws_buf).expect("ws init");
                let start_budget = budget.remaining;

                emit_c_bytes_decl(&mut c_body, "inp", input_bytes);
                writeln!(
                    c_body,
                    "    size_t ws_size = ken_workspace_size(&{ident}, {});",
                    if with_caps { "true" } else { "false" }
                )
                .unwrap();
                writeln!(c_body, "    size_t ws_align = ken_workspace_align();").unwrap();
                writeln!(
                    c_body,
                    "    void* ws_buf = aligned_alloc(ws_align, (ws_size + ws_align - 1) / ws_align * ws_align);"
                )
                .unwrap();
                writeln!(c_body, "    assert(ws_buf != NULL);").unwrap();
                writeln!(c_body, "    KenWorkspace* ws = NULL;").unwrap();
                writeln!(
                    c_body,
                    "    assert(ken_workspace_init(&{ident}, {}, ws_buf, ws_size, &ws, &err) == KEN_STATUS_MATCH);",
                    if with_caps { "true" } else { "false" }
                )
                .unwrap();
                writeln!(c_body, "    KenBudget b = {{ {start_budget}ULL }};").unwrap();

                match row.op.as_str() {
                    "is_match" => {
                        let res = is_match(prog, ws, input_str, &mut budget);
                        writeln!(
                            c_body,
                            "    KenStatus st = ken_is_match(&{ident}, ws, inp, &b, &err);"
                        )
                        .unwrap();
                        match res {
                            Ok(true) => {
                                writeln!(c_body, "    assert(st == KEN_STATUS_MATCH);").unwrap()
                            }
                            Ok(false) => {
                                writeln!(c_body, "    assert(st == KEN_STATUS_NO_MATCH);").unwrap()
                            }
                            Err(e) => emit_c_error_assert(&mut c_body, e),
                        }
                    }
                    "full_match" => {
                        let res = full_match(prog, ws, input_str, &mut budget);
                        writeln!(
                            c_body,
                            "    KenStatus st = ken_full_match(&{ident}, ws, inp, &b, &err);"
                        )
                        .unwrap();
                        match res {
                            Ok(true) => {
                                writeln!(c_body, "    assert(st == KEN_STATUS_MATCH);").unwrap()
                            }
                            Ok(false) => {
                                writeln!(c_body, "    assert(st == KEN_STATUS_NO_MATCH);").unwrap()
                            }
                            Err(e) => emit_c_error_assert(&mut c_body, e),
                        }
                    }
                    "find" => {
                        let res = find(prog, ws, input_str, &mut budget);
                        writeln!(c_body, "    KenSpan sp = {{0, 0}};").unwrap();
                        writeln!(
                            c_body,
                            "    KenStatus st = ken_find(&{ident}, ws, inp, &b, &sp, &err);"
                        )
                        .unwrap();
                        match res {
                            Ok(Some(sp)) => {
                                writeln!(c_body, "    assert(st == KEN_STATUS_MATCH);").unwrap();
                                writeln!(c_body, "    assert(sp.begin == {}U);", sp.begin).unwrap();
                                writeln!(c_body, "    assert(sp.end == {}U);", sp.end).unwrap();
                            }
                            Ok(None) => {
                                writeln!(c_body, "    assert(st == KEN_STATUS_NO_MATCH);").unwrap()
                            }
                            Err(e) => emit_c_error_assert(&mut c_body, e),
                        }
                    }
                    "captures" => {
                        let cap_n = usize::from(prog.capture_count);
                        let mut caps = vec![Capture::none(); cap_n];
                        let res = captures(prog, ws, input_str, &mut budget, &mut caps);
                        writeln!(c_body, "    KenCapture caps[{cap_n}] = {{0}};").unwrap();
                        writeln!(
                            c_body,
                            "    KenStatus st = ken_captures(&{ident}, ws, inp, &b, caps, {cap_n}U, &err);"
                        )
                        .unwrap();
                        match res {
                            Ok(true) => {
                                writeln!(c_body, "    assert(st == KEN_STATUS_MATCH);").unwrap();
                                for (g, cap) in caps.iter().enumerate() {
                                    writeln!(
                                        c_body,
                                        "    assert(caps[{g}].participated == {});",
                                        if cap.participated { "true" } else { "false" }
                                    )
                                    .unwrap();
                                    if cap.participated {
                                        writeln!(
                                            c_body,
                                            "    assert(caps[{g}].span.begin == {}U && caps[{g}].span.end == {}U);",
                                            cap.span.begin, cap.span.end
                                        )
                                        .unwrap();
                                    }
                                }
                            }
                            Ok(false) => {
                                writeln!(c_body, "    assert(st == KEN_STATUS_NO_MATCH);").unwrap()
                            }
                            Err(e) => emit_c_error_assert(&mut c_body, e),
                        }
                    }
                    "iter" => {
                        let cap_n = usize::from(prog.capture_count);
                        let mut cursor = Cursor::new(prog, input_str);
                        let mut caps = vec![Capture::none(); cap_n];
                        writeln!(c_body, "    KenCursor cur;").unwrap();
                        writeln!(c_body, "    ken_cursor_init(&cur, &{ident}, inp);").unwrap();
                        writeln!(c_body, "    KenCapture caps[{cap_n}] = {{0}};").unwrap();
                        writeln!(c_body, "    KenStatus st = KEN_STATUS_NO_MATCH;").unwrap();
                        loop {
                            match cursor.next(ws, &mut budget, &mut caps) {
                                Ok(true) => {
                                    writeln!(
                                        c_body,
                                        "    st = ken_cursor_next(&cur, ws, &b, caps, {cap_n}U, &err);"
                                    )
                                    .unwrap();
                                    writeln!(c_body, "    assert(st == KEN_STATUS_MATCH);")
                                        .unwrap();
                                    for (g, cap) in caps.iter().enumerate() {
                                        writeln!(
                                            c_body,
                                            "    assert(caps[{g}].participated == {});",
                                            if cap.participated { "true" } else { "false" }
                                        )
                                        .unwrap();
                                        if cap.participated {
                                            writeln!(
                                                c_body,
                                                "    assert(caps[{g}].span.begin == {}U && caps[{g}].span.end == {}U);",
                                                cap.span.begin, cap.span.end
                                            )
                                            .unwrap();
                                        }
                                    }
                                }
                                Ok(false) => {
                                    writeln!(
                                        c_body,
                                        "    st = ken_cursor_next(&cur, ws, &b, caps, {cap_n}U, &err);"
                                    )
                                    .unwrap();
                                    writeln!(c_body, "    assert(st == KEN_STATUS_NO_MATCH);")
                                        .unwrap();
                                    break;
                                }
                                Err(e) => {
                                    writeln!(
                                        c_body,
                                        "    st = ken_cursor_next(&cur, ws, &b, caps, {cap_n}U, &err);"
                                    )
                                    .unwrap();
                                    emit_c_error_assert(&mut c_body, e);
                                    break;
                                }
                            }
                        }
                    }
                    other => panic!("{}: unknown op {other}", case.id),
                }

                writeln!(
                    c_body,
                    "    assert(b.remaining == {}ULL);",
                    budget.remaining
                )
                .unwrap();
                writeln!(c_body, "    free(ws_buf);").unwrap();
                writeln!(c_body, "  }}").unwrap();

                unsafe { compiled.destroy(&mut out_alloc) };
            }
        }
    }

    assert!(
        row_count >= 15,
        "expected at least 15 search/group_index rows, got {row_count}"
    );

    let c_src = format!(
        r#"#include "ken.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

{c_defs}
int main(void) {{
{c_body}
    return 0;
}}
"#
    );

    let tmp_dir = std::env::temp_dir().join(format!("ken_c_static_rt_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).expect("create temp dir");

    let c_path = tmp_dir.join("roundtrip.c");
    let bin_path = tmp_dir.join("roundtrip");
    fs::write(&c_path, c_src).expect("write generated C23 source");

    let lib_path = if is_release {
        root.join("target/release/libken.a")
    } else {
        root.join("target/debug/libken.a")
    };
    let inc_path = root.join("ffi/include");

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
    assert!(
        cc_status.success(),
        "clang C23 link failed for generated static programs"
    );

    let run_status = Command::new(&bin_path)
        .status()
        .expect("run generated C23 roundtrip binary");
    let _ = fs::remove_dir_all(&tmp_dir);
    assert!(run_status.success(), "C23 static roundtrip binary failed");
}
