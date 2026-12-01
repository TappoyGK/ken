//! Thompson NFA（PikeVM）検索器および非重複反復検索（`[match.*]`・`[capture.*]`）。
//!
//! `Workspace` 初期化後は動的メモリ確保を一切行わない（`[api.workspace-no-alloc]`）。

use core::mem::{align_of, size_of};
use core::ptr::NonNull;

use crate::alloc_util::align_up;
use crate::program::validate_program;
use crate::types::{
    Budget, Capture, ErrorKind, KEN_ASSERT_END, KEN_ASSERT_START, KEN_CLASS_NEGATED, KEN_OP_ANY,
    KEN_OP_ASSERT, KEN_OP_CHAR, KEN_OP_CLASS, KEN_OP_JUMP, KEN_OP_MATCH, KEN_OP_SAVE, KEN_OP_SPLIT,
    KEN_SPLIT_ALT_FIRST, KenError, KenRange, ProgramRef, Span,
};
use crate::utf8::decode_valid_scalar;

const UNSET: usize = usize::MAX;

#[repr(C)]
#[derive(Clone, Copy)]
struct EpsEntry {
    kind: u8, // 0 = VisitPc, 1 = RestoreSave
    _pad: u8,
    slot: u16,
    pc: u32,
    prev_val: usize,
}

const EPS_VISIT: u8 = 0;
const EPS_RESTORE: u8 = 1;

/// 呼び出し側提供バッファ上の各作業配列オフセット。
#[derive(Clone, Copy)]
struct WsLayout {
    inst_count: usize,
    slot_count: usize,
    with_captures: bool,
    eps_cap: usize,
    total_size: usize,
    visited_off: usize,
    curr_pcs_off: usize,
    next_pcs_off: usize,
    curr_slots_off: usize,
    next_slots_off: usize,
    best_slots_off: usize,
    work_slots_off: usize,
    eps_stack_off: usize,
}

/// 検索用作業領域（`[api.workspace-no-alloc]`）。
///
/// 呼び出し側が提供したバッファの先頭に配置される。
#[repr(C)]
pub struct Workspace {
    layout: WsLayout,
    gen_id: u32,
}

impl Workspace {
    /// 必要なバッファアラインメントを返す。
    pub const fn required_align() -> usize {
        let a = align_of::<Self>();
        let b = align_of::<EpsEntry>();
        let c = align_of::<usize>();
        let ab = if a > b { a } else { b };
        if ab > c { ab } else { c }
    }

    /// 指定した `ProgramRef` とキャプチャ有無に対する必要バッファサイズを返す。
    pub fn required_bytes(prog: ProgramRef<'_>, with_captures: bool) -> Option<usize> {
        compute_layout(prog, with_captures).map(|l| l.total_size)
    }

    /// 呼び出し側提供バッファ上に `Workspace` を初期化する。
    pub fn from_buf<'a>(
        prog: ProgramRef<'_>,
        with_captures: bool,
        buf: &'a mut [u8],
    ) -> Result<&'a mut Self, KenError> {
        validate_program(prog)?;
        let layout = compute_layout(prog, with_captures).ok_or_else(|| {
            KenError::new(
                ErrorKind::InvalidArgument,
                "api.workspace-no-alloc",
                None,
                "workspace size overflow",
            )
        })?;
        let align = Self::required_align();
        let addr = buf.as_ptr() as usize;
        if !addr.is_multiple_of(align) || buf.len() < layout.total_size {
            return Err(KenError::new(
                ErrorKind::InvalidArgument,
                "capi.validation",
                None,
                "workspace buffer too small or misaligned",
            ));
        }

        // SAFETY: アラインメントとサイズを検査済み。先頭に `Workspace` ヘッダを書き、
        // `visited_gen` 領域をゼロ初期化する。
        unsafe {
            let base = buf.as_mut_ptr();
            let ws_ptr = base.cast::<Workspace>();
            ws_ptr.write(Workspace { layout, gen_id: 0 });
            let visited = core::slice::from_raw_parts_mut(
                base.add(layout.visited_off).cast::<u32>(),
                layout.inst_count,
            );
            visited.fill(0);
            Ok(&mut *ws_ptr)
        }
    }

    /// `Workspace` を C 向けの生ポインタとして初期化する内部ヘルパ。
    pub(crate) unsafe fn init_raw(
        prog: ProgramRef<'_>,
        with_captures: bool,
        buf: NonNull<u8>,
        buf_len: usize,
    ) -> Result<NonNull<Self>, KenError> {
        validate_program(prog)?;
        let layout = compute_layout(prog, with_captures).ok_or_else(|| {
            KenError::new(
                ErrorKind::InvalidArgument,
                "api.workspace-no-alloc",
                None,
                "workspace size overflow",
            )
        })?;
        let align = Self::required_align();
        if !(buf.as_ptr() as usize).is_multiple_of(align) || buf_len < layout.total_size {
            return Err(KenError::new(
                ErrorKind::InvalidArgument,
                "capi.validation",
                None,
                "workspace buffer too small or misaligned",
            ));
        }
        // SAFETY: 呼び出し側が `buf` の有効性を保証し、サイズ・アラインメントを検証済み。
        unsafe {
            let base = buf.as_ptr();
            let ws_ptr = base.cast::<Workspace>();
            ws_ptr.write(Workspace { layout, gen_id: 0 });
            let visited = core::slice::from_raw_parts_mut(
                base.add(layout.visited_off).cast::<u32>(),
                layout.inst_count,
            );
            visited.fill(0);
            Ok(NonNull::new_unchecked(ws_ptr))
        }
    }
}

fn compute_layout(prog: ProgramRef<'_>, with_captures: bool) -> Option<WsLayout> {
    let inst_count = prog.insts.len();
    if inst_count == 0 || prog.capture_count == 0 {
        return None;
    }
    let slot_count = if with_captures {
        usize::from(prog.capture_count).checked_mul(2)?
    } else {
        2
    };
    let eps_cap = inst_count.checked_mul(3)?.checked_add(4)?;
    let slot_table_len = inst_count.checked_mul(slot_count)?;

    let mut off = size_of::<Workspace>();

    let visited_off = align_up(off, align_of::<u32>())?;
    off = visited_off.checked_add(inst_count.checked_mul(size_of::<u32>())?)?;

    let curr_pcs_off = align_up(off, align_of::<u32>())?;
    off = curr_pcs_off.checked_add(inst_count.checked_mul(size_of::<u32>())?)?;

    let next_pcs_off = align_up(off, align_of::<u32>())?;
    off = next_pcs_off.checked_add(inst_count.checked_mul(size_of::<u32>())?)?;

    let curr_slots_off = align_up(off, align_of::<usize>())?;
    off = curr_slots_off.checked_add(slot_table_len.checked_mul(size_of::<usize>())?)?;

    let next_slots_off = align_up(off, align_of::<usize>())?;
    off = next_slots_off.checked_add(slot_table_len.checked_mul(size_of::<usize>())?)?;

    let best_slots_off = align_up(off, align_of::<usize>())?;
    off = best_slots_off.checked_add(slot_count.checked_mul(size_of::<usize>())?)?;

    let work_slots_off = align_up(off, align_of::<usize>())?;
    off = work_slots_off.checked_add(slot_count.checked_mul(size_of::<usize>())?)?;

    let eps_stack_off = align_up(off, align_of::<EpsEntry>())?;
    off = eps_stack_off.checked_add(eps_cap.checked_mul(size_of::<EpsEntry>())?)?;

    let total_size = align_up(off, Workspace::required_align())?;

    Some(WsLayout {
        inst_count,
        slot_count,
        with_captures,
        eps_cap,
        total_size,
        visited_off,
        curr_pcs_off,
        next_pcs_off,
        curr_slots_off,
        next_slots_off,
        best_slots_off,
        work_slots_off,
        eps_stack_off,
    })
}

/// 任意位置での部分一致の有無を調べる（`[match.operations]`）。
pub fn is_match(
    prog: ProgramRef<'_>,
    ws: &mut Workspace,
    input: &str,
    budget: &mut Budget,
) -> Result<bool, KenError> {
    let mut caps = [Capture::none(); 1];
    exec_search(prog, ws, input, 0, false, false, budget, &mut caps)
}

/// 入力全体の一致の有無を調べる（`[match.operations]`）。
pub fn full_match(
    prog: ProgramRef<'_>,
    ws: &mut Workspace,
    input: &str,
    budget: &mut Budget,
) -> Result<bool, KenError> {
    let mut caps = [Capture::none(); 1];
    exec_search(prog, ws, input, 0, true, false, budget, &mut caps)
}

/// 最左優先の最初の一致範囲を返す（`[match.operations]`）。
pub fn find(
    prog: ProgramRef<'_>,
    ws: &mut Workspace,
    input: &str,
    budget: &mut Budget,
) -> Result<Option<Span>, KenError> {
    let mut caps = [Capture::none(); 1];
    if exec_search(prog, ws, input, 0, false, false, budget, &mut caps)? {
        Ok(Some(caps[0].span))
    } else {
        Ok(None)
    }
}

/// 最左優先の最初の一致全体と全キャプチャグループを返す（`[match.operations]`）。
pub fn captures(
    prog: ProgramRef<'_>,
    ws: &mut Workspace,
    input: &str,
    budget: &mut Budget,
    out_caps: &mut [Capture],
) -> Result<bool, KenError> {
    if out_caps.len() < usize::from(prog.capture_count) {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "capture output slice too small",
        ));
    }
    exec_search(prog, ws, input, 0, false, true, budget, out_caps)
}

/// 非重複の全件検索カーソル（`[match.iter-next]`）。
#[derive(Clone, Copy, Debug)]
pub struct Cursor<'a> {
    prog: ProgramRef<'a>,
    input: &'a str,
    pos: usize,
    done: bool,
}

impl<'a> Cursor<'a> {
    /// カーソルを先頭位置（`pos = 0`）で初期化する。
    pub const fn new(prog: ProgramRef<'a>, input: &'a str) -> Self {
        Self {
            prog,
            input,
            pos: 0,
            done: false,
        }
    }

    /// 次の非重複一致を取得する。一致時は `Ok(true)`、反復終了時は `Ok(false)` を返す。
    pub fn next(
        &mut self,
        ws: &mut Workspace,
        budget: &mut Budget,
        out_caps: &mut [Capture],
    ) -> Result<bool, KenError> {
        if out_caps.len() < usize::from(self.prog.capture_count) {
            return Err(KenError::new(
                ErrorKind::InvalidArgument,
                "capi.validation",
                None,
                "capture output slice too small",
            ));
        }
        if self.done {
            return Ok(false);
        }

        let want_captures = usize::from(self.prog.capture_count) > 1;
        let matched = exec_search(
            self.prog,
            ws,
            self.input,
            self.pos,
            false,
            want_captures,
            budget,
            out_caps,
        )?;
        if !matched {
            self.done = true;
            return Ok(false);
        }

        let span = out_caps[0].span;
        let input_len = self.input.len();
        if span.begin < span.end {
            self.pos = span.end;
        } else if span.end < input_len {
            let (_, char_len) = decode_valid_scalar(&self.input.as_bytes()[span.end..]);
            self.pos = span.end + char_len;
        } else {
            self.done = true;
        }
        Ok(true)
    }
}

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
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "prog.invariants",
            None,
            "invalid empty program or zero capture_count",
        ));
    }

    let layout = ws.layout;
    if prog.insts.len() > layout.inst_count {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "workspace initialized for smaller program",
        ));
    }
    if want_captures
        && (!layout.with_captures || usize::from(prog.capture_count) * 2 > layout.slot_count)
    {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "workspace not initialized for captures",
        ));
    }
    let bytes = input.as_bytes();
    if start_pos > bytes.len() {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "start offset out of bounds",
        ));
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
                    let end = start.checked_add(len).ok_or_else(invalid_prog_err)?;
                    if len == 0
                        || end > prog.ranges.len()
                        || (inst.flags != 0 && inst.flags != KEN_CLASS_NEGATED)
                    {
                        return Err(invalid_prog_err());
                    }
                    let in_set = class_contains(&prog.ranges[start..end], cp);
                    if inst.flags == KEN_CLASS_NEGATED {
                        !in_set
                    } else {
                        in_set
                    }
                }
                _ => return Err(invalid_prog_err()),
            };

            if char_ok {
                if pc + 1 >= prog.insts.len() {
                    return Err(invalid_prog_err());
                }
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

    ws.gen_id = gen_id;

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

#[inline]
const fn invalid_prog_err() -> KenError {
    KenError::new(
        ErrorKind::InvalidArgument,
        "prog.invariants",
        None,
        "invalid program instruction or operand",
    )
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
        if pc >= inst_count {
            return Err(invalid_prog_err());
        }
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
