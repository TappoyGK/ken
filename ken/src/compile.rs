//! 非再帰パターンパーサおよび Thompson NFA コンパイラ。
//!
//! 構文・エスケープ・文字集合・上限・予算の契約は `docs/spec.md` §2・§3・§5、
//! 命令形式は `docs/program-format.md` に従う。

use core::mem::{align_of, size_of};
use core::ptr::{self, NonNull};

use crate::alloc_util::{RawVec, align_up};
use crate::types::{
    Allocator, Budget, CompileLimits, CompiledProgram, ErrorKind, KEN_ASSERT_END, KEN_ASSERT_START,
    KEN_CLASS_NEGATED, KEN_CLASS_POSITIVE, KEN_OP_ANY, KEN_OP_ASSERT, KEN_OP_CHAR, KEN_OP_CLASS,
    KEN_OP_JUMP, KEN_OP_MATCH, KEN_OP_SAVE, KEN_OP_SPLIT, KEN_SPLIT_ALT_FIRST,
    KEN_SPLIT_NEXT_FIRST, KenError, KenGroupName, KenInst, KenRange,
};
use crate::utf8::decode_valid_scalar;

#[derive(Clone, Copy)]
enum Node {
    Empty,
    Char(u32),
    Any,
    Class {
        range_start: u32,
        range_len: u16,
        negated: bool,
    },
    Anchor(u8),
    Concat {
        start: u32,
        len: u32,
    },
    Alt {
        start: u32,
        len: u32,
    },
    Repeat {
        child: u32,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
    Group {
        child: u32,
        capture_index: Option<u16>,
    },
}

#[derive(Clone, Copy)]
struct GroupFrame {
    open_pos: usize,
    capture_index: Option<u16>,
    items_base: usize,
    branches_base: usize,
}

#[derive(Clone, Copy)]
enum EmitCmd {
    EmitNode(u32),
    EmitInst(KenInst),
    PatchArgToHere(usize),
    EmitJumpAndPatchSplit {
        split_pc: usize,
        loop_pc: u32,
    },
    EmitSplitLoop {
        loop_pc: u32,
        greedy: bool,
    },
    AltAfterBranch {
        alt_start: u32,
        next_idx: u32,
        alt_len: u32,
        split_pc: usize,
        jump_patch_list_base: usize,
    },
    PatchJumpList {
        base: usize,
    },
}

struct Scratch<'a> {
    alloc: &'a mut dyn Allocator,
    nodes: RawVec<Node>,
    child_ids: RawVec<u32>,
    ranges: RawVec<KenRange>,
    temp_ranges: RawVec<KenRange>,
    group_names: RawVec<KenGroupName>,
    name_bytes: RawVec<u8>,
    frames: RawVec<GroupFrame>,
    item_stack: RawVec<u32>,
    branch_stack: RawVec<u32>,
    insts: RawVec<KenInst>,
    emit_stack: RawVec<EmitCmd>,
    jump_patches: RawVec<usize>,
}

impl<'a> Scratch<'a> {
    fn new(alloc: &'a mut dyn Allocator) -> Self {
        Self {
            alloc,
            nodes: RawVec::new(),
            child_ids: RawVec::new(),
            ranges: RawVec::new(),
            temp_ranges: RawVec::new(),
            group_names: RawVec::new(),
            name_bytes: RawVec::new(),
            frames: RawVec::new(),
            item_stack: RawVec::new(),
            branch_stack: RawVec::new(),
            insts: RawVec::new(),
            emit_stack: RawVec::new(),
            jump_patches: RawVec::new(),
        }
    }

    fn free_all(self) {
        let alloc = self.alloc;
        self.nodes.free(alloc);
        self.child_ids.free(alloc);
        self.ranges.free(alloc);
        self.temp_ranges.free(alloc);
        self.group_names.free(alloc);
        self.name_bytes.free(alloc);
        self.frames.free(alloc);
        self.item_stack.free(alloc);
        self.branch_stack.free(alloc);
        self.insts.free(alloc);
        self.emit_stack.free(alloc);
        self.jump_patches.free(alloc);
    }
}

/// パターン文字列をコンパイルし、`out_alloc` 上の単一ブロックへ `CompiledProgram` を構築する。
pub fn compile_into(
    pattern: &str,
    limits: CompileLimits,
    budget: &mut Budget,
    out_alloc: &mut dyn Allocator,
    scratch_alloc: &mut dyn Allocator,
) -> Result<CompiledProgram, KenError> {
    if limits.max_insts == 0 || limits.max_captures == 0 {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "limit.compile",
            None,
            "max_insts and max_captures must be at least 1",
        ));
    }

    let mut s = Scratch::new(scratch_alloc);
    let result = compile_inner(pattern, limits, budget, out_alloc, &mut s);
    s.free_all();
    result
}

fn compile_inner(
    pattern: &str,
    limits: CompileLimits,
    budget: &mut Budget,
    out_alloc: &mut dyn Allocator,
    s: &mut Scratch<'_>,
) -> Result<CompiledProgram, KenError> {
    let bytes = pattern.as_bytes();
    // パターンバイト数分の予算を計上（[budget.model]）
    budget.consume(bytes.len() as u64)?;

    let mut capture_count: u16 = 1; // グループ 0 は一致全体
    let root_node = parse_pattern(bytes, limits, budget, &mut capture_count, s)?;

    // 名前付きキャプチャを名前辞書順にソートし、重複を検査（[syntax.group]・[prog.group-names]）
    sort_and_check_group_names(s)?;

    // AST から NFA 命令列を生成（非再帰）
    emit_program(root_node, limits, budget, s)?;

    // 出力先アロケータへ単一ブロックで配置（[api.three-regions]）
    pack_compiled_program(out_alloc, s, capture_count)
}

fn parse_pattern(
    bytes: &[u8],
    limits: CompileLimits,
    budget: &mut Budget,
    capture_count: &mut u16,
    s: &mut Scratch<'_>,
) -> Result<u32, KenError> {
    let mut pos = 0usize;
    let mut root_branches_base = 0usize;
    let mut root_items_base = 0usize;

    while pos < bytes.len() {
        let b = bytes[pos];
        match b {
            b'(' => {
                let open_pos = pos;
                let depth = s.frames.len() as u32 + 1;
                if depth > limits.max_depth {
                    return Err(KenError::new(
                        ErrorKind::LimitExceeded,
                        "limit.compile",
                        Some(open_pos),
                        "maximum group nesting depth exceeded",
                    ));
                }
                pos += 1;
                let capture_index = if pos < bytes.len() && bytes[pos] == b'?' {
                    pos += 1;
                    if pos >= bytes.len() {
                        return Err(KenError::new(
                            ErrorKind::SyntaxError,
                            "syntax.group",
                            Some(open_pos),
                            "unterminated group header",
                        ));
                    }
                    match bytes[pos] {
                        b':' => {
                            pos += 1;
                            None
                        }
                        b'<' => {
                            pos += 1;
                            let name_start = pos;
                            while pos < bytes.len() && bytes[pos] != b'>' {
                                pos += 1;
                            }
                            if pos >= bytes.len() {
                                return Err(KenError::new(
                                    ErrorKind::SyntaxError,
                                    "syntax.group",
                                    Some(open_pos),
                                    "unterminated named capture group",
                                ));
                            }
                            let name_bytes = &bytes[name_start..pos];
                            pos += 1; // '>' を消費
                            validate_group_name(name_bytes, open_pos, limits.max_name_len)?;
                            // 重複名検査（最大 max_captures 件、2 つ目の開き括弧位置を報告）
                            for existing in s.group_names.as_slice() {
                                let off = existing.name_offset as usize;
                                let len = existing.name_len as usize;
                                if &s.name_bytes.as_slice()[off..off + len] == name_bytes {
                                    return Err(KenError::new(
                                        ErrorKind::SyntaxError,
                                        "syntax.group",
                                        Some(open_pos),
                                        "duplicate capture group name",
                                    ));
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
                            return Err(KenError::new(
                                ErrorKind::SyntaxError,
                                "syntax.group",
                                Some(open_pos),
                                "unsupported group construct",
                            ));
                        }
                    }
                } else {
                    Some(alloc_capture_index(capture_count, limits, open_pos)?)
                };

                let frame = GroupFrame {
                    open_pos,
                    capture_index,
                    items_base: s.item_stack.len(),
                    branches_base: s.branch_stack.len(),
                };
                s.frames.push(s.alloc, frame)?;
            }
            b')' => {
                let Some(frame) = s.frames.pop() else {
                    return Err(KenError::new(
                        ErrorKind::SyntaxError,
                        "syntax.unmatched-delim",
                        Some(pos),
                        "unmatched closing parenthesis",
                    ));
                };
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
                let n = push_node(s, Node::Anchor(KEN_ASSERT_START))?;
                s.item_stack.push(s.alloc, n)?;
            }
            b'$' => {
                pos += 1;
                let n = push_node(s, Node::Anchor(KEN_ASSERT_END))?;
                s.item_stack.push(s.alloc, n)?;
            }
            b'.' => {
                pos += 1;
                let n = push_node(s, Node::Any)?;
                s.item_stack.push(s.alloc, n)?;
            }
            b'[' => {
                let node = parse_char_class(bytes, &mut pos, limits, budget, s)?;
                s.item_stack.push(s.alloc, node)?;
            }
            b']' | b'}' => {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.unmatched-delim",
                    Some(pos),
                    "unmatched closing delimiter",
                ));
            }
            b'*' | b'+' | b'?' | b'{' => {
                let q_pos = pos;
                let items_base = s.frames.last().map_or(root_items_base, |f| f.items_base);
                if s.item_stack.len() <= items_base {
                    return Err(KenError::new(
                        ErrorKind::SyntaxError,
                        "syntax.quantifier",
                        Some(q_pos),
                        "quantifier has nothing to repeat",
                    ));
                }
                let target_id = s.item_stack.pop().unwrap();
                match s.nodes.as_slice()[target_id as usize] {
                    Node::Anchor(_) | Node::Repeat { .. } => {
                        return Err(KenError::new(
                            ErrorKind::SyntaxError,
                            "syntax.quantifier",
                            Some(q_pos),
                            "quantifier cannot apply to anchor or another quantifier",
                        ));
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
                let cp = parse_escape(bytes, &mut pos)?;
                let n = push_node(s, Node::Char(cp))?;
                s.item_stack.push(s.alloc, n)?;
            }
            _ => {
                let (cp, len) = decode_valid_scalar(&bytes[pos..]);
                pos += len;
                let n = push_node(s, Node::Char(cp))?;
                s.item_stack.push(s.alloc, n)?;
            }
        }
    }

    if let Some(unclosed) = s.frames.last() {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "syntax.unmatched-delim",
            Some(unclosed.open_pos),
            "unclosed parenthesis",
        ));
    }

    // ルートの最終連結・選択を確定
    let last_branch = finish_concat(root_items_base, s)?;
    s.branch_stack.push(s.alloc, last_branch)?;
    root_items_base = 0;
    let _ = root_items_base;
    let root = finish_alt(root_branches_base, s)?;
    root_branches_base = 0;
    let _ = root_branches_base;
    Ok(root)
}

fn alloc_capture_index(
    capture_count: &mut u16,
    limits: CompileLimits,
    pos: usize,
) -> Result<u16, KenError> {
    if *capture_count >= limits.max_captures {
        return Err(KenError::new(
            ErrorKind::LimitExceeded,
            "limit.compile",
            Some(pos),
            "maximum capture group count exceeded",
        ));
    }
    let idx = *capture_count;
    *capture_count += 1;
    Ok(idx)
}

fn validate_group_name(name: &[u8], open_pos: usize, max_len: u16) -> Result<(), KenError> {
    if name.is_empty() {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "syntax.group",
            Some(open_pos),
            "empty capture group name",
        ));
    }
    if name.len() > max_len as usize {
        return Err(KenError::new(
            ErrorKind::LimitExceeded,
            "limit.compile",
            Some(open_pos),
            "capture group name exceeds maximum length",
        ));
    }
    let first = name[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "syntax.group",
            Some(open_pos),
            "invalid capture group name start",
        ));
    }
    for &b in &name[1..] {
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return Err(KenError::new(
                ErrorKind::SyntaxError,
                "syntax.group",
                Some(open_pos),
                "invalid character in capture group name",
            ));
        }
    }
    Ok(())
}

fn parse_escape(bytes: &[u8], pos: &mut usize) -> Result<u32, KenError> {
    let esc_pos = *pos;
    *pos += 1; // '\' を消費
    if *pos >= bytes.len() {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "escape.unknown",
            Some(esc_pos),
            "trailing backslash at end of pattern",
        ));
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
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "escape.common",
                    Some(esc_pos),
                    "expected '{' after \\u",
                ));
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
                        return Err(KenError::new(
                            ErrorKind::SyntaxError,
                            "escape.common",
                            Some(esc_pos),
                            "invalid hex digit in \\u{...}",
                        ));
                    }
                };
                digits += 1;
                if digits > 6 {
                    return Err(KenError::new(
                        ErrorKind::SyntaxError,
                        "escape.common",
                        Some(esc_pos),
                        "too many hex digits in \\u{...}",
                    ));
                }
                val = (val << 4) | nib;
                *pos += 1;
            }
            if *pos >= bytes.len() || *pos == hex_start {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "escape.common",
                    Some(esc_pos),
                    "empty or unterminated \\u{...} escape",
                ));
            }
            *pos += 1; // '}' を消費
            if val > 0x10FFFF || (0xD800..=0xDFFF).contains(&val) {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "escape.common",
                    Some(esc_pos),
                    "Unicode scalar value out of range in \\u{...}",
                ));
            }
            Ok(val)
        }
        b'.' | b'^' | b'$' | b'|' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'*' | b'+'
        | b'?' | b'-' | b'"' => Ok(u32::from(b)),
        _ => Err(KenError::new(
            ErrorKind::SyntaxError,
            "escape.unknown",
            Some(esc_pos),
            "unknown escape sequence",
        )),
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
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.unmatched-delim",
                    Some(q_pos),
                    "unclosed quantifier brace",
                ));
            }
            let min = parse_u32_digits(bytes, pos, q_pos)?;
            if *pos >= bytes.len() {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.unmatched-delim",
                    Some(q_pos),
                    "unclosed quantifier brace",
                ));
            }
            if bytes[*pos] == b'}' {
                *pos += 1;
                return Ok((min, Some(min)));
            }
            if bytes[*pos] != b',' {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.quantifier",
                    Some(q_pos),
                    "invalid character in quantifier brace",
                ));
            }
            *pos += 1; // ',' を消費
            if *pos >= bytes.len() {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.unmatched-delim",
                    Some(q_pos),
                    "unclosed quantifier brace",
                ));
            }
            if bytes[*pos] == b'}' {
                *pos += 1;
                return Ok((min, None));
            }
            let max = parse_u32_digits(bytes, pos, q_pos)?;
            if *pos >= bytes.len() {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.unmatched-delim",
                    Some(q_pos),
                    "unclosed quantifier brace",
                ));
            }
            if bytes[*pos] != b'}' {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.quantifier",
                    Some(q_pos),
                    "expected '}' in quantifier",
                ));
            }
            *pos += 1;
            if min > max {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.quantifier",
                    Some(q_pos),
                    "quantifier minimum exceeds maximum",
                ));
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
                KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.quantifier",
                    Some(q_pos),
                    "quantifier bound overflow",
                )
            })?;
        *pos += 1;
    }
    if *pos == start {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "syntax.quantifier",
            Some(q_pos),
            "expected digits in quantifier",
        ));
    }
    Ok(val)
}

fn parse_char_class(
    bytes: &[u8],
    pos: &mut usize,
    limits: CompileLimits,
    budget: &mut Budget,
    s: &mut Scratch<'_>,
) -> Result<u32, KenError> {
    let open_pos = *pos;
    *pos += 1; // '[' を消費
    let negated = if *pos < bytes.len() && bytes[*pos] == b'^' {
        *pos += 1;
        true
    } else {
        false
    };

    if *pos >= bytes.len() {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "syntax.unmatched-delim",
            Some(open_pos),
            "unclosed character class",
        ));
    }
    if bytes[*pos] == b']' {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "class.syntax",
            Some(open_pos),
            "empty character class",
        ));
    }

    s.temp_ranges.clear();
    let mut prev_single: Option<(u32, usize)> = None;
    let mut prev_was_range_or_named = false;

    while *pos < bytes.len() && bytes[*pos] != b']' {
        let item_pos = *pos;
        // 名前付き文字クラス [:name:]
        if bytes[*pos] == b'[' && *pos + 1 < bytes.len() && bytes[*pos + 1] == b':' {
            if let Some((cp, _)) = prev_single.take() {
                s.temp_ranges.push(s.alloc, KenRange { lo: cp, hi: cp })?;
            }
            parse_named_class(bytes, pos, s)?;
            prev_was_range_or_named = true;
            continue;
        }

        // 範囲演算子 '-'
        if bytes[*pos] == b'-' {
            // 先頭または末尾の '-' はリテラル '-'
            if prev_single.is_none() && !prev_was_range_or_named {
                *pos += 1;
                prev_single = Some((u32::from(b'-'), item_pos));
                continue;
            }
            if *pos + 1 < bytes.len() && bytes[*pos + 1] == b']' {
                if let Some((cp, _)) = prev_single.take() {
                    s.temp_ranges.push(s.alloc, KenRange { lo: cp, hi: cp })?;
                }
                *pos += 1;
                s.temp_ranges.push(
                    s.alloc,
                    KenRange {
                        lo: u32::from(b'-'),
                        hi: u32::from(b'-'),
                    },
                )?;
                prev_was_range_or_named = false;
                continue;
            }
            // 直前が名前付きクラスや既に範囲だった場合は構文エラー（例: [a-c-e], [[:digit:]-z]）
            let Some((lo, lo_pos)) = prev_single.take() else {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "class.syntax",
                    Some(item_pos),
                    "invalid range endpoint in character class",
                ));
            };
            *pos += 1; // '-' を消費
            if *pos >= bytes.len() {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "syntax.unmatched-delim",
                    Some(open_pos),
                    "unclosed character class",
                ));
            }
            if bytes[*pos] == b'[' && *pos + 1 < bytes.len() && bytes[*pos + 1] == b':' {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "class.syntax",
                    Some(item_pos),
                    "named class cannot be range endpoint",
                ));
            }
            let hi = parse_class_atom(bytes, pos)?;
            if lo > hi {
                return Err(KenError::new(
                    ErrorKind::SyntaxError,
                    "class.syntax",
                    Some(lo_pos),
                    "character range out of order",
                ));
            }
            s.temp_ranges.push(s.alloc, KenRange { lo, hi })?;
            prev_was_range_or_named = true;
            continue;
        }

        if let Some((cp, _)) = prev_single.take() {
            s.temp_ranges.push(s.alloc, KenRange { lo: cp, hi: cp })?;
        }
        let cp = parse_class_atom(bytes, pos)?;
        prev_single = Some((cp, item_pos));
        prev_was_range_or_named = false;
    }

    if *pos >= bytes.len() || bytes[*pos] != b']' {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "syntax.unmatched-delim",
            Some(open_pos),
            "unclosed character class",
        ));
    }
    *pos += 1; // ']' を消費

    if let Some((cp, _)) = prev_single.take() {
        s.temp_ranges.push(s.alloc, KenRange { lo: cp, hi: cp })?;
    }

    // レンジをソート・正規化して s.ranges へ格納（[prog.class-normalized]）
    sort_ranges(s.temp_ranges.as_mut_slice());
    let range_start = s.ranges.len() as u32;
    let mut prev: Option<KenRange> = None;
    for i in 0..s.temp_ranges.len() {
        let cur = s.temp_ranges.as_slice()[i];
        match prev {
            None => prev = Some(cur),
            Some(mut p) => {
                if cur.lo <= p.hi.saturating_add(1) {
                    if cur.hi > p.hi {
                        p.hi = cur.hi;
                    }
                    prev = Some(p);
                } else {
                    push_range(s, p, limits, budget, open_pos)?;
                    prev = Some(cur);
                }
            }
        }
    }
    if let Some(p) = prev {
        push_range(s, p, limits, budget, open_pos)?;
    }

    let range_len = (s.ranges.len() as u32) - range_start;
    if range_len == 0 || range_len > u32::from(u16::MAX) {
        return Err(KenError::new(
            ErrorKind::LimitExceeded,
            "limit.compile",
            Some(open_pos),
            "character class range count exceeded",
        ));
    }

    push_node(
        s,
        Node::Class {
            range_start,
            range_len: range_len as u16,
            negated,
        },
    )
}

fn parse_class_atom(bytes: &[u8], pos: &mut usize) -> Result<u32, KenError> {
    if bytes[*pos] == b'\\' {
        parse_escape(bytes, pos)
    } else {
        let (cp, len) = decode_valid_scalar(&bytes[*pos..]);
        *pos += len;
        Ok(cp)
    }
}

fn parse_named_class(bytes: &[u8], pos: &mut usize, s: &mut Scratch<'_>) -> Result<(), KenError> {
    let start_pos = *pos;
    *pos += 2; // "[:" を消費
    let name_start = *pos;
    while *pos + 1 < bytes.len() && !(bytes[*pos] == b':' && bytes[*pos + 1] == b']') {
        *pos += 1;
    }
    if *pos + 1 >= bytes.len() {
        return Err(KenError::new(
            ErrorKind::SyntaxError,
            "class.named",
            Some(start_pos),
            "unterminated named character class",
        ));
    }
    let name = &bytes[name_start..*pos];
    *pos += 2; // ":]" を消費

    let list: &[KenRange] = match name {
        b"digit" => &[KenRange { lo: 0x30, hi: 0x39 }],
        b"xdigit" => &[
            KenRange { lo: 0x30, hi: 0x39 },
            KenRange { lo: 0x41, hi: 0x46 },
            KenRange { lo: 0x61, hi: 0x66 },
        ],
        b"lower" => &[KenRange { lo: 0x61, hi: 0x7A }],
        b"upper" => &[KenRange { lo: 0x41, hi: 0x5A }],
        b"alpha" => &[
            KenRange { lo: 0x41, hi: 0x5A },
            KenRange { lo: 0x61, hi: 0x7A },
        ],
        b"alnum" => &[
            KenRange { lo: 0x30, hi: 0x39 },
            KenRange { lo: 0x41, hi: 0x5A },
            KenRange { lo: 0x61, hi: 0x7A },
        ],
        b"word" => &[
            KenRange { lo: 0x30, hi: 0x39 },
            KenRange { lo: 0x41, hi: 0x5A },
            KenRange { lo: 0x5F, hi: 0x5F },
            KenRange { lo: 0x61, hi: 0x7A },
        ],
        b"blank" => &[
            KenRange { lo: 0x09, hi: 0x09 },
            KenRange { lo: 0x20, hi: 0x20 },
        ],
        b"space" => &[
            KenRange { lo: 0x09, hi: 0x0D },
            KenRange { lo: 0x20, hi: 0x20 },
        ],
        b"ascii" => &[KenRange { lo: 0x00, hi: 0x7F }],
        _ => {
            return Err(KenError::new(
                ErrorKind::SyntaxError,
                "class.named",
                Some(start_pos),
                "unknown named character class",
            ));
        }
    };

    for &r in list {
        s.temp_ranges.push(s.alloc, r)?;
    }
    Ok(())
}

fn push_range(
    s: &mut Scratch<'_>,
    r: KenRange,
    limits: CompileLimits,
    budget: &mut Budget,
    pos: usize,
) -> Result<(), KenError> {
    if s.ranges.len() as u32 >= limits.max_ranges {
        return Err(KenError::new(
            ErrorKind::LimitExceeded,
            "limit.compile",
            Some(pos),
            "maximum character class ranges exceeded",
        ));
    }
    budget.consume(1)?;
    s.ranges.push(s.alloc, r)
}

/// ヒープソートで追加確保なし・最悪 O(k log k) でレンジを昇順ソートする。
fn sort_ranges(slice: &mut [KenRange]) {
    let n = slice.len();
    if n < 2 {
        return;
    }
    let less = |a: KenRange, b: KenRange| a.lo < b.lo || (a.lo == b.lo && a.hi < b.hi);

    let sift_down = |arr: &mut [KenRange], mut root: usize, end: usize| loop {
        let left = root * 2 + 1;
        if left >= end {
            break;
        }
        let right = left + 1;
        let mut largest = root;
        if less(arr[largest], arr[left]) {
            largest = left;
        }
        if right < end && less(arr[largest], arr[right]) {
            largest = right;
        }
        if largest == root {
            break;
        }
        arr.swap(root, largest);
        root = largest;
    };

    for start in (0..n / 2).rev() {
        sift_down(slice, start, n);
    }
    for end in (1..n).rev() {
        slice.swap(0, end);
        sift_down(slice, 0, end);
    }
}

fn sort_and_check_group_names(s: &mut Scratch<'_>) -> Result<(), KenError> {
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
                    return Err(KenError::new(
                        ErrorKind::SyntaxError,
                        "syntax.group",
                        None,
                        "duplicate capture group name",
                    ));
                }
                core::cmp::Ordering::Less => break,
            }
        }
        names[j] = key;
    }
    Ok(())
}

fn push_node(s: &mut Scratch<'_>, node: Node) -> Result<u32, KenError> {
    let id = s.nodes.len() as u32;
    s.nodes.push(s.alloc, node)?;
    Ok(id)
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

fn push_inst(
    s: &mut Scratch<'_>,
    inst: KenInst,
    limits: CompileLimits,
    budget: &mut Budget,
) -> Result<usize, KenError> {
    if s.insts.len() as u32 >= limits.max_insts {
        return Err(KenError::new(
            ErrorKind::LimitExceeded,
            "limit.compile",
            None,
            "maximum instruction count exceeded",
        ));
    }
    budget.consume(1)?;
    let pc = s.insts.len();
    s.insts.push(s.alloc, inst)?;
    Ok(pc)
}

/// AST から NFA 命令列を非再帰で生成する。
fn emit_program(
    root: u32,
    limits: CompileLimits,
    budget: &mut Budget,
    s: &mut Scratch<'_>,
) -> Result<(), KenError> {
    // グループ 0 の開始 SAVE 0
    push_inst(
        s,
        KenInst {
            op: KEN_OP_SAVE,
            flags: 0,
            aux: 0,
            arg: 0,
        },
        limits,
        budget,
    )?;

    s.emit_stack.push(s.alloc, EmitCmd::EmitNode(root))?;

    while let Some(cmd) = s.emit_stack.pop() {
        match cmd {
            EmitCmd::EmitInst(inst) => {
                push_inst(s, inst, limits, budget)?;
            }
            EmitCmd::PatchArgToHere(pc) => {
                let target = s.insts.len() as u32;
                s.insts.as_mut_slice()[pc].arg = target;
            }
            EmitCmd::EmitJumpAndPatchSplit { split_pc, loop_pc } => {
                push_inst(
                    s,
                    KenInst {
                        op: KEN_OP_JUMP,
                        flags: 0,
                        aux: 0,
                        arg: loop_pc,
                    },
                    limits,
                    budget,
                )?;
                let after = s.insts.len() as u32;
                s.insts.as_mut_slice()[split_pc].arg = after;
            }
            EmitCmd::EmitSplitLoop { loop_pc, greedy } => {
                push_inst(
                    s,
                    KenInst {
                        op: KEN_OP_SPLIT,
                        flags: if greedy {
                            KEN_SPLIT_ALT_FIRST
                        } else {
                            KEN_SPLIT_NEXT_FIRST
                        },
                        aux: 0,
                        arg: loop_pc,
                    },
                    limits,
                    budget,
                )?;
            }
            EmitCmd::AltAfterBranch {
                alt_start,
                next_idx,
                alt_len,
                split_pc,
                jump_patch_list_base,
            } => {
                // 直前の枝の終端に JUMP(end) を置き、後でまとめてパッチする
                let jump_pc = push_inst(
                    s,
                    KenInst {
                        op: KEN_OP_JUMP,
                        flags: 0,
                        aux: 0,
                        arg: 0,
                    },
                    limits,
                    budget,
                )?;
                s.jump_patches.push(s.alloc, jump_pc)?;

                // 直前の SPLIT の分岐先を次枝の先頭（現在位置）へパッチする
                let next_branch_pc = s.insts.len() as u32;
                s.insts.as_mut_slice()[split_pc].arg = next_branch_pc;

                let branch_node = s.child_ids.as_slice()[(alt_start + next_idx) as usize];
                if next_idx + 1 < alt_len {
                    let next_split_pc = push_inst(
                        s,
                        KenInst {
                            op: KEN_OP_SPLIT,
                            flags: KEN_SPLIT_NEXT_FIRST,
                            aux: 0,
                            arg: 0,
                        },
                        limits,
                        budget,
                    )?;
                    s.emit_stack.push(
                        s.alloc,
                        EmitCmd::AltAfterBranch {
                            alt_start,
                            next_idx: next_idx + 1,
                            alt_len,
                            split_pc: next_split_pc,
                            jump_patch_list_base,
                        },
                    )?;
                    s.emit_stack.push(s.alloc, EmitCmd::EmitNode(branch_node))?;
                } else {
                    s.emit_stack.push(
                        s.alloc,
                        EmitCmd::PatchJumpList {
                            base: jump_patch_list_base,
                        },
                    )?;
                    s.emit_stack.push(s.alloc, EmitCmd::EmitNode(branch_node))?;
                }
            }
            EmitCmd::PatchJumpList { base } => {
                let target = s.insts.len() as u32;
                for i in base..s.jump_patches.len() {
                    let jpc = s.jump_patches.as_slice()[i];
                    s.insts.as_mut_slice()[jpc].arg = target;
                }
                s.jump_patches.truncate(base);
            }
            EmitCmd::EmitNode(node_id) => {
                let node = s.nodes.as_slice()[node_id as usize];
                match node {
                    Node::Empty => {}
                    Node::Char(cp) => {
                        push_inst(
                            s,
                            KenInst {
                                op: KEN_OP_CHAR,
                                flags: 0,
                                aux: 0,
                                arg: cp,
                            },
                            limits,
                            budget,
                        )?;
                    }
                    Node::Any => {
                        push_inst(
                            s,
                            KenInst {
                                op: KEN_OP_ANY,
                                flags: 0,
                                aux: 0,
                                arg: 0,
                            },
                            limits,
                            budget,
                        )?;
                    }
                    Node::Class {
                        range_start,
                        range_len,
                        negated,
                    } => {
                        push_inst(
                            s,
                            KenInst {
                                op: KEN_OP_CLASS,
                                flags: if negated {
                                    KEN_CLASS_NEGATED
                                } else {
                                    KEN_CLASS_POSITIVE
                                },
                                aux: range_len,
                                arg: range_start,
                            },
                            limits,
                            budget,
                        )?;
                    }
                    Node::Anchor(kind) => {
                        push_inst(
                            s,
                            KenInst {
                                op: KEN_OP_ASSERT,
                                flags: kind,
                                aux: 0,
                                arg: 0,
                            },
                            limits,
                            budget,
                        )?;
                    }
                    Node::Group {
                        child,
                        capture_index,
                    } => {
                        if let Some(idx) = capture_index {
                            push_inst(
                                s,
                                KenInst {
                                    op: KEN_OP_SAVE,
                                    flags: 0,
                                    aux: idx * 2,
                                    arg: 0,
                                },
                                limits,
                                budget,
                            )?;
                            s.emit_stack.push(
                                s.alloc,
                                EmitCmd::EmitInst(KenInst {
                                    op: KEN_OP_SAVE,
                                    flags: 0,
                                    aux: idx * 2 + 1,
                                    arg: 0,
                                }),
                            )?;
                        }
                        s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                    }
                    Node::Concat { start, len } => {
                        for i in (0..len).rev() {
                            let child = s.child_ids.as_slice()[(start + i) as usize];
                            s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                        }
                    }
                    Node::Alt { start, len } => {
                        if len == 0 {
                            continue;
                        }
                        if len == 1 {
                            let child = s.child_ids.as_slice()[start as usize];
                            s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                            continue;
                        }
                        let jump_base = s.jump_patches.len();
                        let split_pc = push_inst(
                            s,
                            KenInst {
                                op: KEN_OP_SPLIT,
                                flags: KEN_SPLIT_NEXT_FIRST,
                                aux: 0,
                                arg: 0,
                            },
                            limits,
                            budget,
                        )?;
                        let first_branch = s.child_ids.as_slice()[start as usize];
                        s.emit_stack.push(
                            s.alloc,
                            EmitCmd::AltAfterBranch {
                                alt_start: start,
                                next_idx: 1,
                                alt_len: len,
                                split_pc,
                                jump_patch_list_base: jump_base,
                            },
                        )?;
                        s.emit_stack
                            .push(s.alloc, EmitCmd::EmitNode(first_branch))?;
                    }
                    Node::Repeat {
                        child,
                        min,
                        max,
                        greedy,
                    } => {
                        emit_repeat(child, min, max, greedy, limits, budget, s)?;
                    }
                }
            }
        }
    }

    // グループ 0 の終了 SAVE 1 と MATCH
    push_inst(
        s,
        KenInst {
            op: KEN_OP_SAVE,
            flags: 0,
            aux: 1,
            arg: 0,
        },
        limits,
        budget,
    )?;
    push_inst(
        s,
        KenInst {
            op: KEN_OP_MATCH,
            flags: 0,
            aux: 0,
            arg: 0,
        },
        limits,
        budget,
    )?;

    Ok(())
}

/// 繰り返しノードを非再帰スタックへ展開する。
fn emit_repeat(
    child: u32,
    min: u32,
    max: Option<u32>,
    greedy: bool,
    limits: CompileLimits,
    budget: &mut Budget,
    s: &mut Scratch<'_>,
) -> Result<(), KenError> {
    // 展開回数が上限命令数を超えることが明らかな場合は早期に LimitExceeded
    let check_bound = max.unwrap_or(min);
    if check_bound > limits.max_insts {
        return Err(KenError::new(
            ErrorKind::LimitExceeded,
            "limit.compile",
            None,
            "quantifier expansion exceeds maximum instruction count",
        ));
    }

    match max {
        None => {
            if min == 0 {
                // e* / e*? : loop_pc: SPLIT(next_or_alt, after); child; JUMP(loop_pc); after:
                let loop_pc = s.insts.len() as u32;
                let split_pc = push_inst(
                    s,
                    KenInst {
                        op: KEN_OP_SPLIT,
                        flags: if greedy {
                            KEN_SPLIT_NEXT_FIRST
                        } else {
                            KEN_SPLIT_ALT_FIRST
                        },
                        aux: 0,
                        arg: 0,
                    },
                    limits,
                    budget,
                )?;
                s.emit_stack.push(
                    s.alloc,
                    EmitCmd::EmitJumpAndPatchSplit { split_pc, loop_pc },
                )?;
                s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
            } else {
                // e+ / e{m,} : (m - 1) 回の必須展開 + loop_pc: child; SPLIT(alt_or_next, loop_pc)
                // 注意: 後ろから積むため、まず最後のループを積む。ただし loop_pc は
                // 先行の (m - 1) 回を展開した後の位置で決まるので、先行展開がある場合は
                // 末尾に Repeat { min: 1, max: None } を再投入する！
                if min > 1 {
                    let tail = push_node(
                        s,
                        Node::Repeat {
                            child,
                            min: 1,
                            max: None,
                            greedy,
                        },
                    )?;
                    s.emit_stack.push(s.alloc, EmitCmd::EmitNode(tail))?;
                    for _ in 0..(min - 1) {
                        s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                    }
                } else {
                    let loop_pc = s.insts.len() as u32;
                    s.emit_stack
                        .push(s.alloc, EmitCmd::EmitSplitLoop { loop_pc, greedy })?;
                    s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                }
            }
        }
        Some(max_val) => {
            let opt_count = max_val - min;
            if opt_count > 0 {
                // 任意部分 1 回分ずつ: SPLIT(greedy ? next : alt, after); child; after:
                // 複数回ある場合は 1 回分ずつ展開するノードに分解して先頭から順番に pc を確定させる
                if min == 0 && opt_count == 1 {
                    let split_pc = push_inst(
                        s,
                        KenInst {
                            op: KEN_OP_SPLIT,
                            flags: if greedy {
                                KEN_SPLIT_NEXT_FIRST
                            } else {
                                KEN_SPLIT_ALT_FIRST
                            },
                            aux: 0,
                            arg: 0,
                        },
                        limits,
                        budget,
                    )?;
                    s.emit_stack
                        .push(s.alloc, EmitCmd::PatchArgToHere(split_pc))?;
                    s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                } else {
                    let opt_one = push_node(
                        s,
                        Node::Repeat {
                            child,
                            min: 0,
                            max: Some(1),
                            greedy,
                        },
                    )?;
                    for _ in 0..opt_count {
                        s.emit_stack.push(s.alloc, EmitCmd::EmitNode(opt_one))?;
                    }
                    for _ in 0..min {
                        s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                    }
                }
            } else {
                // min == max_val（固定回数 {m}）
                for _ in 0..min {
                    s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                }
            }
        }
    }
    Ok(())
}

fn pack_compiled_program(
    out_alloc: &mut dyn Allocator,
    s: &Scratch<'_>,
    capture_count: u16,
) -> Result<CompiledProgram, KenError> {
    let inst_count = s.insts.len() as u32;
    let range_count = s.ranges.len() as u32;
    let group_name_count = s.group_names.len() as u32;
    let name_bytes_len = s.name_bytes.len() as u32;

    let mut offset = 0usize;
    let insts_offset = offset;
    offset = offset
        .checked_add(s.insts.len() * size_of::<KenInst>())
        .ok_or_else(oom_err)?;

    let ranges_offset = align_up(offset, align_of::<KenRange>()).ok_or_else(oom_err)?;
    offset = ranges_offset
        .checked_add(s.ranges.len() * size_of::<KenRange>())
        .ok_or_else(oom_err)?;

    let group_names_offset = align_up(offset, align_of::<KenGroupName>()).ok_or_else(oom_err)?;
    offset = group_names_offset
        .checked_add(s.group_names.len() * size_of::<KenGroupName>())
        .ok_or_else(oom_err)?;

    let name_bytes_offset = offset;
    let total_size = name_bytes_offset
        .checked_add(s.name_bytes.len())
        .ok_or_else(oom_err)?;

    let block_align = align_of::<KenInst>()
        .max(align_of::<KenRange>())
        .max(align_of::<KenGroupName>());

    let raw = out_alloc.alloc(total_size, block_align);
    let block = NonNull::new(raw).ok_or_else(oom_err)?;

    // SAFETY: `block` は `total_size` バイト・`block_align` 整列で確保された独立領域。
    unsafe {
        if !s.insts.is_empty() {
            ptr::copy_nonoverlapping(
                s.insts.as_slice().as_ptr(),
                block.as_ptr().add(insts_offset).cast::<KenInst>(),
                s.insts.len(),
            );
        }
        if !s.ranges.is_empty() {
            ptr::copy_nonoverlapping(
                s.ranges.as_slice().as_ptr(),
                block.as_ptr().add(ranges_offset).cast::<KenRange>(),
                s.ranges.len(),
            );
        }
        if !s.group_names.is_empty() {
            ptr::copy_nonoverlapping(
                s.group_names.as_slice().as_ptr(),
                block
                    .as_ptr()
                    .add(group_names_offset)
                    .cast::<KenGroupName>(),
                s.group_names.len(),
            );
        }
        if !s.name_bytes.is_empty() {
            ptr::copy_nonoverlapping(
                s.name_bytes.as_slice().as_ptr(),
                block.as_ptr().add(name_bytes_offset),
                s.name_bytes.len(),
            );
        }
    }

    Ok(CompiledProgram {
        block,
        block_size: total_size,
        block_align,
        insts_offset,
        inst_count,
        ranges_offset,
        range_count,
        group_names_offset,
        group_name_count,
        name_bytes_offset,
        name_bytes_len,
        capture_count,
    })
}

#[inline]
const fn oom_err() -> KenError {
    KenError::new(
        ErrorKind::OutOfMemory,
        "api.allocator",
        None,
        "allocator failed to allocate program block",
    )
}
