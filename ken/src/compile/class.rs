//! 文字集合の解析・ASCII 名前付きクラス・レンジ正規化ソート（`[class.*]`・`[prog.class-normalized]`）。

use crate::types::{Budget, CompileLimits, ErrorKind, KenError, KenRange};
use crate::utf8::decode_valid_scalar;

use super::parse::parse_escape;
use super::{Node, Scratch, push_node};

pub(super) fn parse_char_class(
    bytes: &[u8],
    pos: &mut usize,
    case_insensitive: bool,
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
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"syntax.unmatched-delim",
                None,
                c"unclosed character class",
            )
        }
        .with_offset(Some(open_pos)));
    }
    if bytes[*pos] == b']' {
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"class.syntax",
                None,
                c"empty character class",
            )
        }
        .with_offset(Some(open_pos)));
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
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"class.syntax",
                        None,
                        c"invalid range endpoint in character class",
                    )
                }
                .with_offset(Some(item_pos)));
            };
            *pos += 1; // '-' を消費
            if *pos >= bytes.len() {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"syntax.unmatched-delim",
                        None,
                        c"unclosed character class",
                    )
                }
                .with_offset(Some(open_pos)));
            }
            if bytes[*pos] == b'[' && *pos + 1 < bytes.len() && bytes[*pos + 1] == b':' {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"class.syntax",
                        None,
                        c"named class cannot be range endpoint",
                    )
                }
                .with_offset(Some(item_pos)));
            }
            let hi = parse_class_atom(bytes, pos)?;
            if lo > hi {
                return Err(const {
                    KenError::new(
                        ErrorKind::SyntaxError,
                        c"class.syntax",
                        None,
                        c"character range out of order",
                    )
                }
                .with_offset(Some(lo_pos)));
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
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"syntax.unmatched-delim",
                None,
                c"unclosed character class",
            )
        }
        .with_offset(Some(open_pos)));
    }
    *pos += 1; // ']' を消費

    if let Some((cp, _)) = prev_single.take() {
        s.temp_ranges.push(s.alloc, KenRange { lo: cp, hi: cp })?;
    }

    if case_insensitive {
        expand_ascii_case_ranges(s)?;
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
        return Err(const {
            KenError::new(
                ErrorKind::LimitExceeded,
                c"limit.compile",
                None,
                c"character class range count exceeded",
            )
        }
        .with_offset(Some(open_pos)));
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
        return Err(const {
            KenError::new(
                ErrorKind::SyntaxError,
                c"class.named",
                None,
                c"unterminated named character class",
            )
        }
        .with_offset(Some(start_pos)));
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
            return Err(const {
                KenError::new(
                    ErrorKind::SyntaxError,
                    c"class.named",
                    None,
                    c"unknown named character class",
                )
            }
            .with_offset(Some(start_pos)));
        }
    };

    for &r in list {
        s.temp_ranges.push(s.alloc, r)?;
    }
    Ok(())
}

/// `i` フラグ有効時に ASCII 英字（`A`–`Z`・`a`–`z`）の単一文字を 2 レンジの `Node::Class` へ展開する。
///
/// 非 ASCII・非英字の場合は `Node::Char` をそのまま生成する。
pub(super) fn push_char_atom(
    cp: u32,
    case_insensitive: bool,
    atom_pos: usize,
    limits: CompileLimits,
    budget: &mut Budget,
    s: &mut Scratch<'_>,
) -> Result<u32, KenError> {
    if case_insensitive {
        let pair = if (b'A' as u32..=b'Z' as u32).contains(&cp) {
            Some((cp, cp + 32))
        } else if (b'a' as u32..=b'z' as u32).contains(&cp) {
            Some((cp - 32, cp))
        } else {
            None
        };
        if let Some((upper, lower)) = pair {
            let range_start = s.ranges.len() as u32;
            push_range(
                s,
                KenRange {
                    lo: upper,
                    hi: upper,
                },
                limits,
                budget,
                atom_pos,
            )?;
            push_range(
                s,
                KenRange {
                    lo: lower,
                    hi: lower,
                },
                limits,
                budget,
                atom_pos,
            )?;
            return push_node(
                s,
                Node::Class {
                    range_start,
                    range_len: 2,
                    negated: false,
                },
            );
        }
    }
    push_node(s, Node::Char(cp))
}

fn expand_ascii_case_ranges(s: &mut Scratch<'_>) -> Result<(), KenError> {
    let orig_len = s.temp_ranges.len();
    for i in 0..orig_len {
        let r = s.temp_ranges.as_slice()[i];
        let u_lo = r.lo.max(u32::from(b'A'));
        let u_hi = r.hi.min(u32::from(b'Z'));
        if u_lo <= u_hi {
            s.temp_ranges.push(
                s.alloc,
                KenRange {
                    lo: u_lo + 32,
                    hi: u_hi + 32,
                },
            )?;
        }
        let l_lo = r.lo.max(u32::from(b'a'));
        let l_hi = r.hi.min(u32::from(b'z'));
        if l_lo <= l_hi {
            s.temp_ranges.push(
                s.alloc,
                KenRange {
                    lo: l_lo - 32,
                    hi: l_hi - 32,
                },
            )?;
        }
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
        return Err(const {
            KenError::new(
                ErrorKind::LimitExceeded,
                c"limit.compile",
                None,
                c"maximum character class ranges exceeded",
            )
        }
        .with_offset(Some(pos)));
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
