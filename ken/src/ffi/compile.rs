//! C23 FFI コンパイル API（`[capi.compile]`）。

use crate::compile::compile_into;
use crate::types::{Budget, CompileLimits, KenGroupName, KenInst, KenRange};

use super::{
    CAllocAdapter, KenAllocator, KenCError, KenCompiledProgram, KenProgram, KenStatus, KenUtf8,
    invalid_arg, utf8_to_str, write_error,
};

/// コンパイル上限の既定値を返す（`[capi.compile]`）。
#[unsafe(no_mangle)]
pub extern "C" fn ken_compile_limits_default() -> CompileLimits {
    CompileLimits::default()
}

/// パターンをコンパイルして `out_prog` へ書き込む（`[capi.compile]`）。
///
/// # Safety
/// ポインタ引数はすべて有効な領域を指すこと（`out_err` は NULL 許容）。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_compile(
    pattern: KenUtf8,
    limits: CompileLimits,
    budget: *mut Budget,
    out_alloc: *const KenAllocator,
    scratch_alloc: *const KenAllocator,
    out_prog: *mut KenCompiledProgram,
    out_err: *mut KenCError,
) -> KenStatus {
    if budget.is_null() || out_alloc.is_null() || scratch_alloc.is_null() || out_prog.is_null() {
        return invalid_arg(out_err);
    }
    let pat_str = match unsafe { utf8_to_str(pattern) } {
        Ok(s) => s,
        Err(e) => return write_error(out_err, e),
    };
    let out_raw = unsafe { *out_alloc };
    let scratch_raw = unsafe { *scratch_alloc };
    if out_raw.alloc.is_none() || scratch_raw.alloc.is_none() {
        return invalid_arg(out_err);
    }
    let mut out_adp = CAllocAdapter { raw: out_raw };
    let mut scratch_adp = CAllocAdapter { raw: scratch_raw };
    let b = unsafe { &mut *budget };

    match compile_into(pat_str, limits, b, &mut out_adp, &mut scratch_adp) {
        Ok(compiled) => {
            let base = compiled.block.as_ptr();
            let program = unsafe {
                KenProgram {
                    insts: base.add(compiled.insts_offset).cast::<KenInst>(),
                    inst_count: compiled.inst_count,
                    ranges: if compiled.range_count == 0 {
                        core::ptr::null()
                    } else {
                        base.add(compiled.ranges_offset).cast::<KenRange>()
                    },
                    range_count: compiled.range_count,
                    group_names: if compiled.group_name_count == 0 {
                        core::ptr::null()
                    } else {
                        base.add(compiled.group_names_offset).cast::<KenGroupName>()
                    },
                    group_name_count: compiled.group_name_count,
                    name_bytes: if compiled.name_bytes_len == 0 {
                        core::ptr::null()
                    } else {
                        base.add(compiled.name_bytes_offset)
                    },
                    name_bytes_len: compiled.name_bytes_len,
                    capture_count: compiled.capture_count,
                }
            };
            unsafe {
                out_prog.write(KenCompiledProgram {
                    program,
                    block: compiled.block.as_ptr(),
                    block_size: compiled.block_size,
                    block_align: compiled.block_align,
                });
            }
            KenStatus::Match
        }
        Err(e) => write_error(out_err, e),
    }
}

/// 動的コンパイル済み `KenCompiledProgram` を解放する（`[capi.compile]`）。
///
/// # Safety
/// `prog` は `ken_compile` が初期化した値であり、`out_alloc` は確保時と同じアロケータであること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_compiled_program_destroy(
    prog: *mut KenCompiledProgram,
    out_alloc: *const KenAllocator,
) {
    if prog.is_null() || out_alloc.is_null() {
        return;
    }
    let p = unsafe { &mut *prog };
    let alloc = unsafe { *out_alloc };
    if !p.block.is_null()
        && p.block_size > 0
        && let Some(dealloc) = alloc.dealloc
    {
        unsafe { dealloc(alloc.ctx, p.block, p.block_size, p.block_align) };
    }
    p.block = core::ptr::null_mut();
    p.block_size = 0;
    p.block_align = 0;
}
