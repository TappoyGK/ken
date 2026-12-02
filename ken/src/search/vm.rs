//! PikeVM 実行ループおよび ε 閉包展開（`[match.*]`・`[capture.*]`）。

use crate::types::{
    Budget, Capture, ErrorKind, KEN_ASSERT_END, KEN_ASSERT_START, KEN_CLASS_NEGATED, KEN_OP_ANY,
    KEN_OP_ASSERT, KEN_OP_CHAR, KEN_OP_CLASS, KEN_OP_JUMP, KEN_OP_MATCH, KEN_OP_SAVE, KEN_OP_SPLIT,
    KEN_SPLIT_ALT_FIRST, KenError, KenRange, ProgramRef,
};
use crate::utf8::decode_valid_scalar;

use super::workspace::{EPS_RESTORE, EPS_VISIT, EpsEntry, Workspace};

const UNSET: usize = usize::MAX;

#[allow(clippy::too_many_arguments)]
pub(crate) fn exec_search(
    prog: ProgramRef<'_>,
    ws: &mut Workspace,
    input: &str,
    start_pos: usize,
    full: bool,
    want_captures: bool,
    budget: &mut Budget,
    out_caps: &mut [Capture],
) -> Result<bool, KenError> {
    if prog.insts.is_empty() || prog.capture_count == 0 {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"prog.invariants",
                None,
                c"invalid empty program or zero capture_count",
            )
        });
    }

    let layout = ws.layout;
    if prog.insts.len() > layout.inst_count {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"api.validation",
                None,
                c"workspace initialized for smaller program",
            )
        });
    }
    if want_captures
        && (!layout.with_captures || usize::from(prog.capture_count) * 2 > layout.slot_count)
    {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"api.validation",
                None,
                c"workspace not initialized for captures",
            )
        });
    }
    let bytes = input.as_bytes();
    if start_pos > bytes.len() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"api.validation",
                None,
                c"start offset out of bounds",
            )
        });
    }

    let slot_count = if want_captures {
        usize::from(prog.capture_count) * 2
    } else {
        2
    };

    // SAFETY: `ws` は `layout.total_size` バイトの有効な独自バッファ先頭を指し、
    // 各スライスは互いに重ならない。
    let base = (ws as *mut Workspace).cast::<u8>();
    let (
        visited,
        curr_pcs_buf,
        next_pcs_buf,
        curr_slots_buf,
        next_slots_buf,
        best_slots,
        work_slots,
        eps_stack,
    ) = unsafe {
        (
            core::slice::from_raw_parts_mut(
                base.add(layout.visited_off).cast::<u32>(),
                layout.inst_count,
            ),
            core::slice::from_raw_parts_mut(
                base.add(layout.curr_pcs_off).cast::<u32>(),
                layout.inst_count,
            ),
            core::slice::from_raw_parts_mut(
                base.add(layout.next_pcs_off).cast::<u32>(),
                layout.inst_count,
            ),
            core::slice::from_raw_parts_mut(
                base.add(layout.curr_slots_off).cast::<usize>(),
                layout.inst_count * layout.slot_count,
            ),
            core::slice::from_raw_parts_mut(
                base.add(layout.next_slots_off).cast::<usize>(),
                layout.inst_count * layout.slot_count,
            ),
            core::slice::from_raw_parts_mut(
                base.add(layout.best_slots_off).cast::<usize>(),
                layout.slot_count,
            ),
            core::slice::from_raw_parts_mut(
                base.add(layout.work_slots_off).cast::<usize>(),
                layout.slot_count,
            ),
            core::slice::from_raw_parts_mut(
                base.add(layout.eps_stack_off).cast::<EpsEntry>(),
                layout.eps_cap,
            ),
        )
    };

    let mut gen_id = ws.gen_id;
    let mut curr_pcs = curr_pcs_buf;
    let mut next_pcs = next_pcs_buf;
    let mut curr_slots = curr_slots_buf;
    let mut next_slots = next_slots_buf;
    let mut curr_len = 0usize;
    let mut matched = false;
    best_slots[..slot_count].fill(UNSET);

    let mut pos = start_pos;
    let loop_res: Result<(), KenError> = (|| {
        loop {
            // 1. 新規スレッドの投入（未一致時のみ。full_match は start_pos == 0 でのみ投入）
            let can_start = !matched && (!full || pos == start_pos);
            if can_start {
                if curr_len == 0 {
                    gen_id = next_gen(gen_id, visited);
                }
                work_slots[..slot_count].fill(UNSET);
                add_epsilon_closure(
                    prog,
                    0,
                    pos,
                    bytes.len(),
                    slot_count,
                    want_captures,
                    budget,
                    gen_id,
                    visited,
                    curr_pcs,
                    curr_slots,
                    &mut curr_len,
                    work_slots,
                    eps_stack,
                )?;
            }

            // 2. 現在位置で優先順にスレッドを処理
            let is_eof = pos == bytes.len();
            let (cp, char_len) = if is_eof {
                (0u32, 0usize)
            } else {
                decode_valid_scalar(&bytes[pos..])
            };

            let mut next_len = 0usize;
            gen_id = next_gen(gen_id, visited);

            for tid in 0..curr_len {
                let pc = curr_pcs[tid] as usize;
                let inst = prog.insts[pc];
                let t_slots = &curr_slots[tid * slot_count..(tid + 1) * slot_count];

                if inst.op == KEN_OP_MATCH {
                    budget.consume(1)?;
                    if !full || is_eof {
                        matched = true;
                        best_slots[..slot_count].copy_from_slice(t_slots);
                        // 最左優先: これより低優先のスレッドはすべて打ち切る
                        break;
                    }
                    continue;
                }

                if is_eof {
                    continue;
                }

                budget.consume(1)?;
                let char_ok = match inst.op {
                    KEN_OP_CHAR => cp == inst.arg,
                    KEN_OP_ANY => cp != 0x000A,
                    KEN_OP_CLASS => {
                        let start = inst.arg as usize;
                        let len = inst.aux as usize;
                        let in_set = class_contains(&prog.ranges[start..start + len], cp);
                        if inst.flags == KEN_CLASS_NEGATED {
                            !in_set
                        } else {
                            in_set
                        }
                    }
                    _ => {
                        debug_assert!(false, "unexpected opcode in active thread list");
                        false
                    }
                };

                if char_ok {
                    work_slots[..slot_count].copy_from_slice(t_slots);
                    add_epsilon_closure(
                        prog,
                        (pc + 1) as u32,
                        pos + char_len,
                        bytes.len(),
                        slot_count,
                        want_captures,
                        budget,
                        gen_id,
                        visited,
                        next_pcs,
                        next_slots,
                        &mut next_len,
                        work_slots,
                        eps_stack,
                    )?;
                }
            }

            core::mem::swap(&mut curr_pcs, &mut next_pcs);
            core::mem::swap(&mut curr_slots, &mut next_slots);
            curr_len = next_len;

            if is_eof {
                break;
            }
            if matched && curr_len == 0 {
                break;
            }
            if full && curr_len == 0 {
                break;
            }
            pos += char_len;
        }
        Ok(())
    })();

    // エラーによる途中打ち切り時も含めて世代番号を必ず書き戻し、次回の再利用で visited が衝突しないようにする
    ws.gen_id = gen_id;
    loop_res?;

    if !matched {
        return Ok(false);
    }

    let out_groups = if want_captures {
        usize::from(prog.capture_count)
    } else {
        1
    };
    for g in 0..out_groups {
        let b = best_slots[g * 2];
        let e = best_slots[g * 2 + 1];
        if b != UNSET && e != UNSET {
            out_caps[g] = Capture::some(b, e);
        } else {
            out_caps[g] = Capture::none();
        }
    }
    Ok(true)
}

#[inline]
fn next_gen(gen_id: u32, visited: &mut [u32]) -> u32 {
    let next = gen_id.wrapping_add(1);
    if next == 0 {
        visited.fill(0);
        1
    } else {
        next
    }
}

#[inline]
fn class_contains(ranges: &[KenRange], cp: u32) -> bool {
    let mut lo = 0usize;
    let mut hi = ranges.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let r = ranges[mid];
        if cp < r.lo {
            hi = mid;
        } else if cp > r.hi {
            lo = mid + 1;
        } else {
            return true;
        }
    }
    false
}

const INVALID_PROG_ERR: KenError = KenError::new(
    ErrorKind::InvalidArgument,
    c"prog.invariants",
    None,
    c"invalid program instruction or operand",
);

#[inline]
const fn invalid_prog_err() -> KenError {
    INVALID_PROG_ERR
}

#[allow(clippy::too_many_arguments)]
fn add_epsilon_closure(
    prog: ProgramRef<'_>,
    start_pc: u32,
    pos: usize,
    input_len: usize,
    slot_count: usize,
    want_captures: bool,
    budget: &mut Budget,
    gen_id: u32,
    visited: &mut [u32],
    list_pcs: &mut [u32],
    list_slots: &mut [usize],
    list_len: &mut usize,
    work_slots: &mut [usize],
    eps_stack: &mut [EpsEntry],
) -> Result<(), KenError> {
    let inst_count = prog.insts.len();
    let max_prog_slot = u32::from(prog.capture_count) * 2;
    let mut sp = 0usize;
    eps_stack[sp] = EpsEntry {
        kind: EPS_VISIT,
        _pad: 0,
        slot: 0,
        pc: start_pc,
        prev_val: 0,
    };
    sp += 1;

    while sp > 0 {
        sp -= 1;
        let entry = eps_stack[sp];
        if entry.kind == EPS_RESTORE {
            work_slots[entry.slot as usize] = entry.prev_val;
            continue;
        }

        let pc = entry.pc as usize;
        debug_assert!(pc < inst_count);
        if visited[pc] == gen_id {
            continue;
        }
        visited[pc] = gen_id;

        let inst = prog.insts[pc];
        match inst.op {
            KEN_OP_JUMP => {
                budget.consume(1)?;
                if (inst.arg as usize) >= inst_count {
                    return Err(invalid_prog_err());
                }
                eps_stack[sp] = EpsEntry {
                    kind: EPS_VISIT,
                    _pad: 0,
                    slot: 0,
                    pc: inst.arg,
                    prev_val: 0,
                };
                sp += 1;
            }
            KEN_OP_SPLIT => {
                budget.consume(1)?;
                if pc + 1 >= inst_count
                    || (inst.arg as usize) >= inst_count
                    || (inst.flags != 0 && inst.flags != KEN_SPLIT_ALT_FIRST)
                {
                    return Err(invalid_prog_err());
                }
                let next_pc = (pc + 1) as u32;
                let (high, low) = if inst.flags == KEN_SPLIT_ALT_FIRST {
                    (inst.arg, next_pc)
                } else {
                    (next_pc, inst.arg)
                };
                // LIFO のため低優先を先に、高優先を後に積む
                eps_stack[sp] = EpsEntry {
                    kind: EPS_VISIT,
                    _pad: 0,
                    slot: 0,
                    pc: low,
                    prev_val: 0,
                };
                sp += 1;
                eps_stack[sp] = EpsEntry {
                    kind: EPS_VISIT,
                    _pad: 0,
                    slot: 0,
                    pc: high,
                    prev_val: 0,
                };
                sp += 1;
            }
            KEN_OP_SAVE => {
                budget.consume(1)?;
                if pc + 1 >= inst_count || u32::from(inst.aux) >= max_prog_slot {
                    return Err(invalid_prog_err());
                }
                let slot = inst.aux as usize;
                if slot < slot_count {
                    let prev_val = work_slots[slot];
                    work_slots[slot] = pos;
                    eps_stack[sp] = EpsEntry {
                        kind: EPS_RESTORE,
                        _pad: 0,
                        slot: inst.aux,
                        pc: 0,
                        prev_val,
                    };
                    sp += 1;
                }
                eps_stack[sp] = EpsEntry {
                    kind: EPS_VISIT,
                    _pad: 0,
                    slot: 0,
                    pc: (pc + 1) as u32,
                    prev_val: 0,
                };
                sp += 1;
            }
            KEN_OP_ASSERT => {
                budget.consume(1)?;
                if pc + 1 >= inst_count {
                    return Err(invalid_prog_err());
                }
                let ok = match inst.flags {
                    KEN_ASSERT_START => pos == 0,
                    KEN_ASSERT_END => pos == input_len,
                    _ => return Err(invalid_prog_err()),
                };
                if ok {
                    eps_stack[sp] = EpsEntry {
                        kind: EPS_VISIT,
                        _pad: 0,
                        slot: 0,
                        pc: (pc + 1) as u32,
                        prev_val: 0,
                    };
                    sp += 1;
                }
            }
            KEN_OP_CHAR | KEN_OP_ANY | KEN_OP_CLASS | KEN_OP_MATCH => {
                if inst.op != KEN_OP_MATCH && pc + 1 >= inst_count {
                    return Err(invalid_prog_err());
                }
                if inst.op == KEN_OP_CLASS {
                    let start = inst.arg as usize;
                    let len = inst.aux as usize;
                    let end = start.checked_add(len).ok_or_else(invalid_prog_err)?;
                    if len == 0
                        || end > prog.ranges.len()
                        || (inst.flags != 0 && inst.flags != KEN_CLASS_NEGATED)
                    {
                        return Err(invalid_prog_err());
                    }
                }
                if want_captures {
                    budget.consume(slot_count as u64)?;
                }
                let idx = *list_len;
                list_pcs[idx] = pc as u32;
                let dst = &mut list_slots[idx * slot_count..(idx + 1) * slot_count];
                dst.copy_from_slice(&work_slots[..slot_count]);
                *list_len = idx + 1;
            }
            _ => return Err(invalid_prog_err()),
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::KenInst;

    #[repr(C, align(64))]
    struct AlignedBuf([u8; 4096]);

    #[test]
    fn gen_id_wraparound_resets_visited_and_preserves_results() {
        // パターン `(a+)` に相当する最小 NFA 命令列
        static INSTS: [KenInst; 7] = [
            KenInst {
                op: KEN_OP_SAVE,
                flags: 0,
                aux: 0,
                arg: 0,
            },
            KenInst {
                op: KEN_OP_SAVE,
                flags: 0,
                aux: 2,
                arg: 0,
            },
            KenInst {
                op: KEN_OP_CHAR,
                flags: 0,
                aux: 0,
                arg: 'a' as u32,
            },
            KenInst {
                op: KEN_OP_SPLIT,
                flags: KEN_SPLIT_ALT_FIRST,
                aux: 0,
                arg: 2,
            },
            KenInst {
                op: KEN_OP_SAVE,
                flags: 0,
                aux: 3,
                arg: 0,
            },
            KenInst {
                op: KEN_OP_SAVE,
                flags: 0,
                aux: 1,
                arg: 0,
            },
            KenInst {
                op: KEN_OP_MATCH,
                flags: 0,
                aux: 0,
                arg: 0,
            },
        ];
        let prog = ProgramRef {
            insts: &INSTS,
            ranges: &[],
            group_names: &[],
            name_bytes: &[],
            capture_count: 2,
        };

        let mut buf_base = AlignedBuf([0u8; 4096]);
        let ws_base = Workspace::from_buf(prog, true, &mut buf_base.0).unwrap();
        let mut b_base = Budget::new(100_000);
        let mut caps_base = [Capture::none(); 2];
        let ok_base = exec_search(
            prog,
            ws_base,
            "xxaaayy",
            0,
            false,
            true,
            &mut b_base,
            &mut caps_base,
        )
        .unwrap();
        assert!(ok_base);

        // gen_id を u32::MAX - 2 に進めてラップアラウンドを跨ぐ検索を複数回実行
        let mut buf_wrap = AlignedBuf([0u8; 4096]);
        let ws_wrap = Workspace::from_buf(prog, true, &mut buf_wrap.0).unwrap();
        ws_wrap.gen_id = u32::MAX - 2;

        for _ in 0..4 {
            let mut b_wrap = Budget::new(100_000);
            let mut caps_wrap = [Capture::none(); 2];
            let ok_wrap = exec_search(
                prog,
                ws_wrap,
                "xxaaayy",
                0,
                false,
                true,
                &mut b_wrap,
                &mut caps_wrap,
            )
            .unwrap();
            assert_eq!(ok_wrap, ok_base);
            assert_eq!(caps_wrap, caps_base);
            assert_eq!(b_wrap.remaining, b_base.remaining);
        }
        // ラップアラウンドして小さい世代番号へ戻っていることを確認
        assert!(ws_wrap.gen_id < 1000);
    }
}
