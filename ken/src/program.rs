//! 不変 `ProgramRef` の整合性検証（`[prog.invariants]`）と名前解決（`[capture.names]`）。

use crate::types::{
    ErrorKind, KEN_ASSERT_END, KEN_ASSERT_LINE_END, KEN_ASSERT_LINE_START, KEN_ASSERT_START,
    KEN_CLASS_NEGATED, KEN_CLASS_POSITIVE, KEN_OP_ANY, KEN_OP_ASSERT, KEN_OP_CHAR, KEN_OP_CLASS,
    KEN_OP_JUMP, KEN_OP_MATCH, KEN_OP_SAVE, KEN_OP_SPLIT, KEN_SPLIT_ALT_FIRST,
    KEN_SPLIT_NEXT_FIRST, KenError, ProgramRef,
};

#[inline]
fn is_valid_scalar(cp: u32) -> bool {
    cp <= 0x10FFFF && !(0xD800..=0xDFFF).contains(&cp)
}

/// `ProgramRef` が `[prog.invariants]` をすべて満たすことを検証する。
pub fn validate_program(prog: ProgramRef<'_>) -> Result<(), KenError> {
    let inst_count = prog.insts.len();
    if inst_count == 0 || inst_count > u32::MAX as usize {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"prog.invariants",
                None,
                c"program must have at least one instruction",
            )
        });
    }
    if prog.capture_count == 0 {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"prog.invariants",
                None,
                c"program capture_count must be at least 1",
            )
        });
    }
    let max_slot = u32::from(prog.capture_count) * 2;
    let range_count = prog.ranges.len();

    for (pc, inst) in prog.insts.iter().enumerate() {
        let has_next = pc + 1 < inst_count;
        match inst.op {
            KEN_OP_CHAR => {
                if !has_next || !is_valid_scalar(inst.arg) {
                    return Err(const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"invalid CHAR instruction",
                        )
                    });
                }
            }
            KEN_OP_ANY => {
                if !has_next {
                    return Err(const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"ANY instruction at end of program",
                        )
                    });
                }
            }
            KEN_OP_CLASS => {
                if !has_next
                    || (inst.flags != KEN_CLASS_POSITIVE && inst.flags != KEN_CLASS_NEGATED)
                    || inst.aux == 0
                {
                    return Err(const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"invalid CLASS instruction",
                        )
                    });
                }
                let start = inst.arg as usize;
                let len = inst.aux as usize;
                let end = start.checked_add(len).ok_or(
                    const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"CLASS range overflow",
                        )
                    },
                )?;
                if end > range_count {
                    return Err(const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"CLASS range out of bounds",
                        )
                    });
                }
                let slice = &prog.ranges[start..end];
                for (idx, r) in slice.iter().enumerate() {
                    if !is_valid_scalar(r.lo) || !is_valid_scalar(r.hi) || r.lo > r.hi {
                        return Err(const {
                            KenError::new(
                                ErrorKind::InvalidArgument,
                                c"prog.class-normalized",
                                None,
                                c"invalid character range",
                            )
                        });
                    }
                    if idx > 0 {
                        let prev = slice[idx - 1];
                        if prev.hi.saturating_add(1) >= r.lo {
                            return Err(const {
                                KenError::new(
                                    ErrorKind::InvalidArgument,
                                    c"prog.class-normalized",
                                    None,
                                    c"character class ranges are not normalized",
                                )
                            });
                        }
                    }
                }
            }
            KEN_OP_SPLIT => {
                if !has_next
                    || (inst.flags != KEN_SPLIT_NEXT_FIRST && inst.flags != KEN_SPLIT_ALT_FIRST)
                    || (inst.arg as usize) >= inst_count
                {
                    return Err(const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"invalid SPLIT instruction",
                        )
                    });
                }
            }
            KEN_OP_JUMP => {
                if (inst.arg as usize) >= inst_count {
                    return Err(const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"JUMP target out of bounds",
                        )
                    });
                }
            }
            KEN_OP_SAVE => {
                if !has_next || u32::from(inst.aux) >= max_slot {
                    return Err(const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"invalid SAVE instruction",
                        )
                    });
                }
            }
            KEN_OP_ASSERT => {
                if !has_next
                    || !matches!(
                        inst.flags,
                        KEN_ASSERT_START
                            | KEN_ASSERT_END
                            | KEN_ASSERT_LINE_START
                            | KEN_ASSERT_LINE_END
                    )
                {
                    return Err(const {
                        KenError::new(
                            ErrorKind::InvalidArgument,
                            c"prog.invariants",
                            None,
                            c"invalid ASSERT instruction",
                        )
                    });
                }
            }
            KEN_OP_MATCH => {}
            _ => {
                return Err(const {
                    KenError::new(
                        ErrorKind::InvalidArgument,
                        c"prog.invariants",
                        None,
                        c"unknown instruction opcode",
                    )
                });
            }
        }
    }

    // 名前付きキャプチャ表の検証（[prog.group-names]・[prog.invariants]）
    let mut prev_name: Option<&[u8]> = None;
    for entry in prog.group_names {
        let off = entry.name_offset as usize;
        let len = entry.name_len as usize;
        let end = off.checked_add(len).ok_or(
            const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"prog.invariants",
                    None,
                    c"group name offset overflow",
                )
            },
        )?;
        if len == 0
            || end > prog.name_bytes.len()
            || entry.group_index == 0
            || entry.group_index >= prog.capture_count
        {
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"prog.invariants",
                    None,
                    c"invalid group name entry",
                )
            });
        }
        let cur = &prog.name_bytes[off..end];
        if let Some(prev) = prev_name
            && prev >= cur
        {
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"prog.group-names",
                    None,
                    c"group names are not strictly sorted",
                )
            });
        }
        prev_name = Some(cur);
    }

    Ok(())
}

/// 名前付きキャプチャのグループ番号を O(log G) 二分探索で解決する（`[capture.names]`）。
pub fn group_index(prog: ProgramRef<'_>, name: &str) -> Option<usize> {
    let target = name.as_bytes();
    let mut lo = 0usize;
    let mut hi = prog.group_names.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = prog.group_names[mid];
        let off = entry.name_offset as usize;
        let end = off + entry.name_len as usize;
        let mid_name = &prog.name_bytes[off..end];
        match mid_name.cmp(target) {
            core::cmp::Ordering::Equal => return Some(entry.group_index as usize),
            core::cmp::Ordering::Less => lo = mid + 1,
            core::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}
