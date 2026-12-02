//! `docs/spec.md`・`docs/spec-cases.md`・`docs/spec-cases/*.md` のパーサ。

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

#[allow(dead_code)]
pub(crate) struct ExpectedRow {
    pub(crate) op: String,
    pub(crate) limits_spec: String,
    pub(crate) result: String,
    pub(crate) value: String,
}

#[allow(dead_code)]
pub(crate) struct SpecCase {
    pub(crate) id: String,
    pub(crate) main_rule: String,
    pub(crate) expected_rule: Option<String>,
    pub(crate) pattern: Option<Vec<u8>>,
    pub(crate) input: Option<Vec<u8>>,
    pub(crate) rows: Vec<ExpectedRow>,
}

pub(crate) fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

#[allow(dead_code)]
pub(crate) fn collect_spec_rules() -> HashSet<String> {
    let mut rules = HashSet::new();
    let text = fs::read_to_string(repo_root().join("docs/spec.md")).expect("read spec.md");
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("**[")
            && let Some(end) = rest.find("]**")
        {
            rules.insert(rest[..end].to_string());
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

pub(crate) fn parse_index_table(md: &str) -> Vec<(String, String, usize)> {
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

pub(crate) fn parse_cases_file(text: &str) -> Vec<SpecCase> {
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
