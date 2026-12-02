//! 非再帰パターンパーサ（エスケープ・量指定子・グループ・連結・選択）。
//!
//! 構文規則は `docs/spec.md` §2・§3 に従う。

use crate::types::{
    Budget, CompileLimits, ErrorKind, KEN_ASSERT_END, KEN_ASSERT_LINE_END, KEN_ASSERT_LINE_START,
    KEN_ASSERT_START, KenError, KenGroupName,
};
use crate::utf8::decode_valid_scalar;

use super::class::{parse_char_class, push_char_atom};
use super::{GroupFrame, Node, Scratch, push_node};

const FLAG_CASE_INSENSITIVE: u8 = 1 << 0;
const FLAG_MULTILINE: u8 = 1 << 1;

pub(super) fn parse_pattern(
    bytes: &[u8],
    limits: CompileLimits,
    budget: &mut Budget,
    capture_count: &mut u16,
    s: &mut Scratch<'_>,
) -> Result<u32, KenError> {
    let mut pos = 0usize;
    let mut flags = 0u8;
    let root_branches_base = 0usize;
    let root_items_base = 0usize;

    while pos < bytes.len() {
        let b = bytes[pos];
        match b {
            b'(' => {
                let open_pos = pos;
                let depth = s.frames.len() as u32 + 1;
                if depth > limits.max_depth {
                    return Err(const {
                        KenError::new(
                            ErrorKind::LimitExceeded,
                            c"limit.compile",
                            None,
                            c"maximum group nesting depth exceeded",
                        )
                    }
                    .with_offset(Some(open_pos)));
                }
                pos += 1;
                let prev_flags = flags;
                let capture_index = if pos < bytes.len() && bytes[pos] == b'?' {
                    pos += 1;
                    if pos >= bytes.len() {
                        return Err(const {
                            KenError::new(
                                ErrorKind::SyntaxError,
                                c"syntax.group",
                                None,
                                c"unterminated group header",
                            )
                        }
                        .with_offset(Some(open_pos)));
                    }
                    match bytes[pos] {
                        b':' => {
                            pos += 1;
                            None
                        }
                        b'i' | b'm' => {
                            let mut seen = 0u8;
                            while pos < bytes.len() && bytes[pos] != b':' {
                                let bit = match bytes[pos] {
                                    b'i' => FLAG_CASE_INSENSITIVE,
                                    b'm' => FLAG_MULTILINE,
                                    _ => {
                                        return Err(const {
                                            KenError::new(
                                                ErrorKind::SyntaxError,
                                                c"syntax.group",
                                                None,
                                                c"unsupported inline flag in group header",
                                            )
                                        }
                                        .with_offset(Some(open_pos)));
                                    }
                                };
                                if (seen & bit) != 0 {
                                    return Err(const {
                                        KenError::new(
                                            ErrorKind::SyntaxError,
                                            c"syntax.group",
                                            None,
                                            c"duplicate inline flag in group header",
                                        )
                                    }
                                    .with_offset(Some(open_pos)));
                                }
                                seen |= bit;
                                pos += 1;
                            }
                            if pos >= bytes.len() || bytes[pos] != b':' {
                                return Err(const {
                                    KenError::new(
                                        ErrorKind::SyntaxError,
                                        c"syntax.group",
                                        None,
                                        c"unscoped inline flag group is not supported",
                                    )
                                }
                                .with_offset(Some(open_pos)));
                            }
                            pos += 1; // ':' を消費
                            flags |= seen;
                            None
                        }
                        b'<' => {
                            pos += 1;
                            let name_start = pos;
                            while pos < bytes.len() && bytes[pos] != b'>' {
                                pos += 1;
                            }
                            if pos >= bytes.len() {
                                return Err(const {
                                    KenError::new(
                                        ErrorKind::SyntaxError,
                                        c"syntax.group",
                                        None,
                                        c"unterminated named capture group",
                                    )
                                }
                                .with_offset(Some(open_pos)));
                            }
                            let name_bytes = &bytes[name_start..pos];
                            pos += 1; // '>' を消費
                            validate_group_name(name_bytes, open_pos, limits.max_name_len)?;
                            // 重複名検査（最大 max_captures 件、2 つ目の開き括弧位置を報告）
                            for existing in s.group_names.as_slice() {
                                let off = existing.name_offset as usize;
                                let len = existing.name_len as usize;
                                if &s.name_bytes.as_slice()[off..off + len] == name_bytes {
                                    return Err(const {
                                        KenError::new(
                                            ErrorKind::SyntaxError,
                                            c"syntax.group",
                                            None,
                                            c"duplicate capture group name",
                                        )
                                    }
                                    .with_offset(Some(open_pos)));
                                }
                            }
                            let idx = alloc_capture_index(capture_count, limits, open_pos)?;
                            let name_offset = s.name_bytes.len() as u32;
                            s.name_bytes.extend_from_slice(s.alloc, name_bytes)?;
                            s.group_names.push(
                                s.alloc,
                                KenGroupName {
                                    name_offset,
                                    name_len: name_bytes.len() as u16,
                                    group_index: idx,
                                },
                            )?;
                            Some(idx)
                        }
                        _ => {
                            return Err(const {
                                KenError::new(
                                    ErrorKind::SyntaxError,
                                    c"syntax.group",
                                    None,
                                    c"unsupported group construct",
                                )
                            }
                            .with_offset(Some(open_pos)));
                        }
                    }
                } else {
                    Some(alloc_capture_index(capture_count, limits, open_pos)?)
                };

                let frame = GroupFrame {
                    open_pos,
                    capture_index,
                    prev_flags,
                    items_base: s.item_stack.len(),
                    branches_base: s.branch_stack.len(),
                };
                s.frames.push(s.alloc, frame)?;
            }
            b')' => {
                let Some(frame) = s.frames.pop() else {
                    return Err(const {
                        KenError::new(
                            ErrorKind::SyntaxError,
                            c"syntax.unmatched-delim",
                            None,
                            c"unmatched closing parenthesis",
                        )
                    }
                    .with_offset(Some(pos)));
                };
                flags = frame.prev_flags;
                pos += 1;
                let branch_node = finish_concat(frame.items_base, s)?;
                s.branch_stack.push(s.alloc, branch_node)?;
                let alt_node = finish_alt(frame.branches_base, s)?;
                let group_node = push_node(
                    s,
                    Node::Group {
                        child: alt_node,
                        capture_index: frame.capture_index,
                    },
                )?;
                s.item_stack.push(s.alloc, group_node)?;
            }
            b'|' => {
                pos += 1;
                let items_base = s.frames.last().map_or(root_items_base, |f| f.items_base);
                let branch_node = finish_concat(items_base, s)?;
                s.branch_stack.push(s.alloc, branch_node)?;
            }
            b'^' => {
                pos += 1;
                let kind = if (flags & FLAG_MULTILINE) != 0 {
                    KEN_ASSERT_LINE_START
                } else {
                    KEN_ASSERT_START
                };
                let n = push_node(s, Node::Anchor(kind))?;
                s.item_stack.push(s.alloc, n)?;
            }
            b'$' => {
                pos += 1;
                let kind = if (flags & FLAG_MULTILINE) != 0 {
                    KEN_ASSERT_LINE_END
                } else {
                    KEN_ASSERT_END
                };
                let n = push_node(s, Node::Anchor(kind))?;
                s.item_stack.push(s.alloc, n)?;
            }
            b'.' => {
                pos += 1;
                let n = push_node(s, Node::Any)?;
                s.item_stack.push(s.alloc, n)?;
            }
            b'[' => {
                let node = parse_char_class(
                    bytes,
                    &mut pos,
                    (flags & FLAG_CASE_INSENSITIVE) != 0,
                    limits,
                    budget,
                    s,
                )?;
                s.item_stack.push(s.alloc, node)?;
            }
            b']' | b'}' => {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.unmatched-delim",
                        None,
                        c"unmatched closing delimiter",
                    )
                }
                .with_offset(Some(pos)));
            }
            b'*' | b'+' | b'?' | b'{' => {
                let q_pos = pos;
                let items_base = s.frames.last().map_or(root_items_base, |f| f.items_base);
                if s.item_stack.len() <= items_base {
                    return Err(const {
                        KenError::new(
                            ErrorKind::SyntaxError,
                            c"syntax.quantifier",
                            None,
                            c"quantifier has nothing to repeat",
                        )
                    }
                    .with_offset(Some(q_pos)));
                }
                let target_id = s.item_stack.pop().unwrap();
                match s.nodes.as_slice()[target_id as usize] {
                    Node::Anchor(_) | Node::Repeat { .. } => {
                        return Err(const {
                            KenError::new(
                                ErrorKind::SyntaxError,
                                c"syntax.quantifier",
                                None,
                                c"quantifier cannot apply to anchor or another quantifier",
                            )
                        }
                        .with_offset(Some(q_pos)));
                    }
                    _ => {}
                }
                let (min, max) = parse_quantifier_bounds(bytes, &mut pos)?;
                let greedy = if pos < bytes.len() && bytes[pos] == b'?' {
                    pos += 1;
                    false
                } else {
                    true
                };
                let rep = push_node(
                    s,
                    Node::Repeat {
                        child: target_id,
                        min,
                        max,
                        greedy,
                    },
                )?;
                s.item_stack.push(s.alloc, rep)?;
            }
            b'\\' => {
                let atom_pos = pos;
                let cp = parse_escape(bytes, &mut pos)?;
                let n = push_char_atom(
                    cp,
                    (flags & FLAG_CASE_INSENSITIVE) != 0,
                    atom_pos,
                    limits,
                    budget,
                    s,
                )?;
                s.item_stack.push(s.alloc, n)?;
            }
            _ => {
                let atom_pos = pos;
                let (cp, len) = decode_valid_scalar(&bytes[pos..]);
                pos += len;
                let n = push_char_atom(
                    cp,
                    (flags & FLAG_CASE_INSENSITIVE) != 0,
                    atom_pos,
                    limits,
                    budget,
                    s,
                )?;
                s.item_stack.push(s.alloc, n)?;
            }
        }
    }

    if let Some(unclosed) = s.frames.last() {
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"syntax.unmatched-delim",
                None,
                c"unclosed parenthesis",
            )
        }
        .with_offset(Some(unclosed.open_pos)));
    }

    // ルートの最終連結・選択を確定
    let last_branch = finish_concat(root_items_base, s)?;
    s.branch_stack.push(s.alloc, last_branch)?;
    finish_alt(root_branches_base, s)
}

fn alloc_capture_index(
    capture_count: &mut u16,
    limits: CompileLimits,
    pos: usize,
) -> Result<u16, KenError> {
    if *capture_count >= limits.max_captures {
        return Err(const {
            KenError::new(
                ErrorKind::LimitExceeded,
                c"limit.compile",
                None,
                c"maximum capture group count exceeded",
            )
        }
        .with_offset(Some(pos)));
    }
    let idx = *capture_count;
    *capture_count += 1;
    Ok(idx)
}

fn validate_group_name(name: &[u8], open_pos: usize, max_len: u16) -> Result<(), KenError> {
    if name.is_empty() {
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"syntax.group",
                None,
                c"empty capture group name",
            )
        }
        .with_offset(Some(open_pos)));
    }
    if name.len() > max_len as usize {
        return Err(const {
            KenError::new(
                ErrorKind::LimitExceeded,
                c"limit.compile",
                None,
                c"capture group name exceeds maximum length",
            )
        }
        .with_offset(Some(open_pos)));
    }
    let first = name[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"syntax.group",
                None,
                c"invalid capture group name start",
            )
        }
        .with_offset(Some(open_pos)));
    }
    for &b in &name[1..] {
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return Err(const {
                KenError::new(
                    ErrorKind::SyntaxError,
                    c"syntax.group",
                    None,
                    c"invalid character in capture group name",
                )
            }
            .with_offset(Some(open_pos)));
        }
    }
    Ok(())
}

pub(super) fn parse_escape(bytes: &[u8], pos: &mut usize) -> Result<u32, KenError> {
    let esc_pos = *pos;
    *pos += 1; // '\' を消費
    if *pos >= bytes.len() {
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"escape.unknown",
                None,
                c"trailing backslash at end of pattern",
            )
        }
        .with_offset(Some(esc_pos)));
    }
    let b = bytes[*pos];
    *pos += 1;
    match b {
        b'0' => Ok(0x0000),
        b'n' => Ok(0x000A),
        b'r' => Ok(0x000D),
        b't' => Ok(0x0009),
        b'\\' => Ok(u32::from(b'\\')),
        b'u' => {
            if *pos >= bytes.len() || bytes[*pos] != b'{' {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"escape.common",
                        None,
                        c"expected '{' after \\u",
                    )
                }
                .with_offset(Some(esc_pos)));
            }
            *pos += 1; // '{' を消費
            let hex_start = *pos;
            let mut val: u32 = 0;
            let mut digits: usize = 0;
            while *pos < bytes.len() && bytes[*pos] != b'}' {
                let d = bytes[*pos];
                let nib = match d {
                    b'0'..=b'9' => u32::from(d - b'0'),
                    b'a'..=b'f' => u32::from(d - b'a' + 10),
                    b'A'..=b'F' => u32::from(d - b'A' + 10),
                    _ => {
                        return Err(const {
                            KenError::new(
                                ErrorKind::SyntaxError,
                                c"escape.common",
                                None,
                                c"invalid hex digit in \\u{...}",
                            )
                        }
                        .with_offset(Some(esc_pos)));
                    }
                };
                digits += 1;
                if digits > 6 {
                    return Err(const {
                        KenError::new(
                            ErrorKind::SyntaxError,
                            c"escape.common",
                            None,
                            c"too many hex digits in \\u{...}",
                        )
                    }
                    .with_offset(Some(esc_pos)));
                }
                val = (val << 4) | nib;
                *pos += 1;
            }
            if *pos >= bytes.len() || *pos == hex_start {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"escape.common",
                        None,
                        c"empty or unterminated \\u{...} escape",
                    )
                }
                .with_offset(Some(esc_pos)));
            }
            *pos += 1; // '}' を消費
            if val > 0x10FFFF || (0xD800..=0xDFFF).contains(&val) {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"escape.common",
                        None,
                        c"Unicode scalar value out of range in \\u{...}",
                    )
                }
                .with_offset(Some(esc_pos)));
            }
            Ok(val)
        }
        b'.' | b'^' | b'$' | b'|' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'*' | b'+'
        | b'?' | b'-' | b'"' => Ok(u32::from(b)),
        _ => Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"escape.unknown",
                None,
                c"unknown escape sequence",
            )
        }
        .with_offset(Some(esc_pos))),
    }
}

fn parse_quantifier_bounds(bytes: &[u8], pos: &mut usize) -> Result<(u32, Option<u32>), KenError> {
    let q_pos = *pos;
    let b = bytes[*pos];
    *pos += 1;
    match b {
        b'*' => Ok((0, None)),
        b'+' => Ok((1, None)),
        b'?' => Ok((0, Some(1))),
        b'{' => {
            if *pos >= bytes.len() {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.unmatched-delim",
                        None,
                        c"unclosed quantifier brace",
                    )
                }
                .with_offset(Some(q_pos)));
            }
            let min = parse_u32_digits(bytes, pos, q_pos)?;
            if *pos >= bytes.len() {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.unmatched-delim",
                        None,
                        c"unclosed quantifier brace",
                    )
                }
                .with_offset(Some(q_pos)));
            }
            if bytes[*pos] == b'}' {
                *pos += 1;
                return Ok((min, Some(min)));
            }
            if bytes[*pos] != b',' {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.quantifier",
                        None,
                        c"invalid character in quantifier brace",
                    )
                }
                .with_offset(Some(q_pos)));
            }
            *pos += 1; // ',' を消費
            if *pos >= bytes.len() {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.unmatched-delim",
                        None,
                        c"unclosed quantifier brace",
                    )
                }
                .with_offset(Some(q_pos)));
            }
            if bytes[*pos] == b'}' {
                *pos += 1;
                return Ok((min, None));
            }
            let max = parse_u32_digits(bytes, pos, q_pos)?;
            if *pos >= bytes.len() {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.unmatched-delim",
                        None,
                        c"unclosed quantifier brace",
                    )
                }
                .with_offset(Some(q_pos)));
            }
            if bytes[*pos] != b'}' {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.quantifier",
                        None,
                        c"expected '}' in quantifier",
                    )
                }
                .with_offset(Some(q_pos)));
            }
            *pos += 1;
            if min > max {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.quantifier",
                        None,
                        c"quantifier minimum exceeds maximum",
                    )
                }
                .with_offset(Some(q_pos)));
            }
            Ok((min, Some(max)))
        }
        _ => unreachable!(),
    }
}

fn parse_u32_digits(bytes: &[u8], pos: &mut usize, q_pos: usize) -> Result<u32, KenError> {
    let start = *pos;
    let mut val: u32 = 0;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        let d = u32::from(bytes[*pos] - b'0');
        val = val
            .checked_mul(10)
            .and_then(|v| v.checked_add(d))
            .ok_or_else(|| {
                const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.quantifier",
                        None,
                        c"quantifier bound overflow",
                    )
                }
                .with_offset(Some(q_pos))
            })?;
        *pos += 1;
    }
    if *pos == start {
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"syntax.quantifier",
                None,
                c"expected digits in quantifier",
            )
        }
        .with_offset(Some(q_pos)));
    }
    Ok(val)
}

pub(super) fn sort_and_check_group_names(s: &mut Scratch<'_>) -> Result<(), KenError> {
    let n = s.group_names.len();
    if n < 2 {
        return Ok(());
    }
    // 名前数は最大 max_captures（既定 64）のため挿入ソートで十分かつ決定的
    let bytes = s.name_bytes.as_slice();
    let names = s.group_names.as_mut_slice();
    for i in 1..n {
        let key = names[i];
        let key_slice =
            &bytes[key.name_offset as usize..key.name_offset as usize + key.name_len as usize];
        let mut j = i;
        while j > 0 {
            let prev = names[j - 1];
            let prev_slice = &bytes
                [prev.name_offset as usize..prev.name_offset as usize + prev.name_len as usize];
            match prev_slice.cmp(key_slice) {
                core::cmp::Ordering::Greater => {
                    names[j] = prev;
                    j -= 1;
                }
                core::cmp::Ordering::Equal => {
                    return Err(const {
                        KenError::new(
                            ErrorKind::SyntaxError,
                            c"syntax.group",
                            None,
                            c"duplicate capture group name",
                        )
                    });
                }
                core::cmp::Ordering::Less => break,
            }
        }
        names[j] = key;
    }
    Ok(())
}

fn finish_concat(items_base: usize, s: &mut Scratch<'_>) -> Result<u32, KenError> {
    let count = s.item_stack.len() - items_base;
    if count == 0 {
        return push_node(s, Node::Empty);
    }
    if count == 1 {
        return Ok(s.item_stack.pop().unwrap());
    }
    let start = s.child_ids.len() as u32;
    for i in items_base..s.item_stack.len() {
        let id = s.item_stack.as_slice()[i];
        s.child_ids.push(s.alloc, id)?;
    }
    s.item_stack.truncate(items_base);
    push_node(
        s,
        Node::Concat {
            start,
            len: count as u32,
        },
    )
}

fn finish_alt(branches_base: usize, s: &mut Scratch<'_>) -> Result<u32, KenError> {
    let count = s.branch_stack.len() - branches_base;
    if count == 0 {
        return push_node(s, Node::Empty);
    }
    if count == 1 {
        return Ok(s.branch_stack.pop().unwrap());
    }
    let start = s.child_ids.len() as u32;
    for i in branches_base..s.branch_stack.len() {
        let id = s.branch_stack.as_slice()[i];
        s.child_ids.push(s.alloc, id)?;
    }
    s.branch_stack.truncate(branches_base);
    push_node(
        s,
        Node::Alt {
            start,
            len: count as u32,
        },
    )
}
