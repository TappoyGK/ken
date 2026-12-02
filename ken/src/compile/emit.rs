//! AST から Thompson NFA 命令列への非再帰コード生成（`docs/program-format.md`）。

use crate::types::{
    Budget, CompileLimits, ErrorKind, KEN_CLASS_NEGATED, KEN_CLASS_POSITIVE, KEN_OP_ANY,
    KEN_OP_ASSERT, KEN_OP_CHAR, KEN_OP_CLASS, KEN_OP_JUMP, KEN_OP_MATCH, KEN_OP_SAVE, KEN_OP_SPLIT,
    KEN_SPLIT_ALT_FIRST, KEN_SPLIT_NEXT_FIRST, KenError, KenInst,
};

use super::{EmitCmd, Node, Scratch, push_node};

fn push_inst(
    s: &mut Scratch<'_>,
    inst: KenInst,
    limits: CompileLimits,
    budget: &mut Budget,
) -> Result<usize, KenError> {
    if s.insts.len() as u32 >= limits.max_insts {
        return Err(const {
            KenError::new(
                ErrorKind::LimitExceeded,
                c"limit.compile",
                None,
                c"maximum instruction count exceeded",
            )
        });
    }
    budget.consume(1)?;
    let pc = s.insts.len();
    s.insts.push(s.alloc, inst)?;
    Ok(pc)
}

/// AST から NFA 命令列を非再帰で生成する。
pub(super) fn emit_program(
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
    let check_bound = max.unwrap_or(min);
    if check_bound > limits.max_insts {
        return Err(const {
            KenError::new(
                ErrorKind::LimitExceeded,
                c"limit.compile",
                None,
                c"quantifier expansion exceeds maximum instruction count",
            )
        });
    }

    match max {
        None => {
            if min == 0 {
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
            } else if min > 1 {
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
        Some(max_val) => {
            let opt_count = max_val - min;
            if opt_count > 0 {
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
                for _ in 0..min {
                    s.emit_stack.push(s.alloc, EmitCmd::EmitNode(child))?;
                }
            }
        }
    }
    Ok(())
}
