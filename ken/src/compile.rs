//! 非再帰パターンパーサおよび Thompson NFA コンパイラの入口。
//!
//! 構文・エスケープ・文字集合・上限・予算の契約は `docs/spec.md` §2・§3・§5、
//! 命令形式は `docs/program-format.md` に従う。

mod class;
mod emit;
mod parse;

use core::mem::{align_of, size_of};
use core::ptr::{self, NonNull};

use crate::alloc_util::{RawVec, align_up};
use crate::types::{
    Allocator, Budget, CompileLimits, CompiledProgram, ErrorKind, KenError, KenGroupName, KenInst,
    KenRange,
};

#[derive(Clone, Copy)]
pub(super) enum Node {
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
pub(super) struct GroupFrame {
    pub(super) open_pos: usize,
    pub(super) capture_index: Option<u16>,
    pub(super) prev_flags: u8,
    pub(super) items_base: usize,
    pub(super) branches_base: usize,
}

#[derive(Clone, Copy)]
pub(super) enum EmitCmd {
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

pub(super) struct Scratch<'a> {
    pub(super) alloc: &'a mut dyn Allocator,
    pub(super) nodes: RawVec<Node>,
    pub(super) child_ids: RawVec<u32>,
    pub(super) ranges: RawVec<KenRange>,
    pub(super) temp_ranges: RawVec<KenRange>,
    pub(super) group_names: RawVec<KenGroupName>,
    pub(super) name_bytes: RawVec<u8>,
    pub(super) frames: RawVec<GroupFrame>,
    pub(super) item_stack: RawVec<u32>,
    pub(super) branch_stack: RawVec<u32>,
    pub(super) insts: RawVec<KenInst>,
    pub(super) emit_stack: RawVec<EmitCmd>,
    pub(super) jump_patches: RawVec<usize>,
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

pub(super) fn push_node(s: &mut Scratch<'_>, node: Node) -> Result<u32, KenError> {
    let id = s.nodes.len() as u32;
    s.nodes.push(s.alloc, node)?;
    Ok(id)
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
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"limit.compile",
                None,
                c"max_insts and max_captures must be at least 1",
            )
        });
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
    let root_node = parse::parse_pattern(bytes, limits, budget, &mut capture_count, s)?;

    // 名前付きキャプチャを名前辞書順にソートし、重複を検査（[syntax.group]・[prog.group-names]）
    parse::sort_and_check_group_names(s)?;

    // AST から NFA 命令列を生成（非再帰）
    emit::emit_program(root_node, limits, budget, s)?;

    // 出力先アロケータへ単一ブロックで配置（[api.three-regions]）
    pack_compiled_program(out_alloc, s, capture_count)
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
    const {
        KenError::new(
            ErrorKind::OutOfMemory,
            c"api.allocator",
            None,
            c"allocator failed to allocate program block",
        )
    }
}
