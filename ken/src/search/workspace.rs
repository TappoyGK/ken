//! 検索用作業領域（`Workspace`）のレイアウト計算と初期化（`[api.workspace-no-alloc]`）。

use core::mem::{align_of, size_of};
use core::ptr::NonNull;

use crate::alloc_util::align_up;
use crate::program::validate_program;
use crate::types::{ErrorKind, KenError, ProgramRef};

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct EpsEntry {
    pub(super) kind: u8, // 0 = VisitPc, 1 = RestoreSave
    pub(super) _pad: u8,
    pub(super) slot: u16,
    pub(super) pc: u32,
    pub(super) prev_val: usize,
}

pub(super) const EPS_VISIT: u8 = 0;
pub(super) const EPS_RESTORE: u8 = 1;

/// 呼び出し側提供バッファ上の各作業配列オフセット。
#[derive(Clone, Copy)]
pub(super) struct WsLayout {
    pub(super) inst_count: usize,
    pub(super) slot_count: usize,
    pub(super) with_captures: bool,
    pub(super) eps_cap: usize,
    pub(super) total_size: usize,
    pub(super) visited_off: usize,
    pub(super) curr_pcs_off: usize,
    pub(super) next_pcs_off: usize,
    pub(super) curr_slots_off: usize,
    pub(super) next_slots_off: usize,
    pub(super) best_slots_off: usize,
    pub(super) work_slots_off: usize,
    pub(super) eps_stack_off: usize,
}

/// 検索用作業領域（`[api.workspace-no-alloc]`）。
///
/// 呼び出し側が提供したバッファの先頭に配置される。
#[repr(C)]
pub struct Workspace {
    pub(super) layout: WsLayout,
    pub(super) gen_id: u32,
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
        let layout = compute_layout(prog, with_captures).ok_or(
            const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"api.validation",
                    None,
                    c"workspace size overflow",
                )
            },
        )?;
        let align = Self::required_align();
        let addr = buf.as_ptr() as usize;
        if !addr.is_multiple_of(align) || buf.len() < layout.total_size {
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"api.validation",
                    None,
                    c"workspace buffer too small or misaligned",
                )
            });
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
        let layout = compute_layout(prog, with_captures).ok_or(
            const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"api.validation",
                    None,
                    c"workspace size overflow",
                )
            },
        )?;
        let align = Self::required_align();
        if !(buf.as_ptr() as usize).is_multiple_of(align) || buf_len < layout.total_size {
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"capi.validation",
                    None,
                    c"workspace buffer too small or misaligned",
                )
            });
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
