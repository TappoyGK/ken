//! C23 FFI 実装（`docs/api.md` §3）。
//!
//! 公開識別子は `ken_`（関数）・`Ken`（型）・`KEN_`（定数・列挙子）で始める。

mod compile;
mod search;

use core::ffi::c_char;

use crate::types::{Allocator, ErrorKind, KenError, KenGroupName, KenInst, KenRange, ProgramRef};

pub use compile::{ken_compile, ken_compile_limits_default, ken_compiled_program_destroy};
pub use search::{
    ken_captures, ken_cursor_init, ken_cursor_next, ken_find, ken_full_match, ken_group_index,
    ken_is_match, ken_program_validate, ken_utf8_validate, ken_workspace_align, ken_workspace_init,
    ken_workspace_size,
};

/// C23 FFI 状態コード（`docs/api.md` §3.1）。
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KenStatus {
    Match = 0,
    NoMatch = 1,
    SyntaxError = 2,
    InvalidUtf8 = 3,
    LimitExceeded = 4,
    BudgetExceeded = 5,
    OutOfMemory = 6,
    InvalidArgument = 7,
}

const _: () = assert!(core::mem::size_of::<KenStatus>() == 4);

/// C23 FFI 診断エラー構造体（`docs/api.md` §3.1）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KenCError {
    pub status: KenStatus,
    pub rule_id: *const c_char,
    pub message: *const c_char,
    pub has_offset: bool,
    pub byte_offset: usize,
}

/// C23 FFI UTF-8 参照（`docs/api.md` §3.1）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KenUtf8 {
    pub bytes: *const u8,
    pub len: usize,
}

/// C23 FFI 外部アロケータ（`docs/api.md` §3.1、`RinAllocator` と同一契約）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KenAllocator {
    pub ctx: *mut core::ffi::c_void,
    pub alloc: Option<unsafe extern "C" fn(*mut core::ffi::c_void, usize, usize) -> *mut u8>,
    pub dealloc: Option<unsafe extern "C" fn(*mut core::ffi::c_void, *mut u8, usize, usize)>,
}

/// C23 FFI 不変プログラム記述子（`docs/api.md` §3.1）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KenProgram {
    pub insts: *const KenInst,
    pub inst_count: u32,
    pub ranges: *const KenRange,
    pub range_count: u32,
    pub group_names: *const KenGroupName,
    pub group_name_count: u32,
    pub name_bytes: *const u8,
    pub name_bytes_len: u32,
    pub capture_count: u16,
}

/// C23 FFI 動的コンパイル済みプログラム（`docs/api.md` §3.1）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KenCompiledProgram {
    pub program: KenProgram,
    pub block: *mut u8,
    pub block_size: usize,
    pub block_align: usize,
}

/// C23 FFI 反復検索カーソル（`docs/api.md` §3.1）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KenCursor {
    pub prog: *const KenProgram,
    pub input: KenUtf8,
    pub pos: usize,
    pub done: bool,
}

pub(super) struct CAllocAdapter {
    pub(super) raw: KenAllocator,
}

// SAFETY: 呼び出し側が `KenAllocator` の契約（`docs/api.md` §3.1）を満たすことを前提とする。
unsafe impl Allocator for CAllocAdapter {
    fn alloc(&mut self, size: usize, align: usize) -> *mut u8 {
        if size == 0 {
            return core::ptr::null_mut();
        }
        match self.raw.alloc {
            Some(f) => unsafe { f(self.raw.ctx, size, align) },
            None => core::ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8, size: usize, align: usize) {
        if size == 0 || ptr.is_null() {
            return;
        }
        if let Some(f) = self.raw.dealloc {
            unsafe { f(self.raw.ctx, ptr, size, align) };
        }
    }
}

fn error_kind_to_status(kind: ErrorKind) -> KenStatus {
    match kind {
        ErrorKind::SyntaxError => KenStatus::SyntaxError,
        ErrorKind::InvalidUtf8 => KenStatus::InvalidUtf8,
        ErrorKind::LimitExceeded => KenStatus::LimitExceeded,
        ErrorKind::BudgetExceeded => KenStatus::BudgetExceeded,
        ErrorKind::OutOfMemory => KenStatus::OutOfMemory,
        ErrorKind::InvalidArgument => KenStatus::InvalidArgument,
    }
}

pub(super) fn write_error(out_err: *mut KenCError, err: KenError) -> KenStatus {
    let status = error_kind_to_status(err.kind);
    if !out_err.is_null() {
        let rule_id = if err.rule_id_cstr() == c"api.validation" {
            c"capi.validation"
        } else {
            err.rule_id_cstr()
        };
        // SAFETY: 呼び出し側が有効な `out_err` ポインタを渡している。
        unsafe {
            out_err.write(KenCError {
                status,
                rule_id: rule_id.as_ptr(),
                message: err.message_cstr().as_ptr(),
                has_offset: err.byte_offset.is_some(),
                byte_offset: err.byte_offset.unwrap_or(0),
            });
        }
    }
    status
}

pub(super) fn invalid_arg(out_err: *mut KenCError) -> KenStatus {
    write_error(
        out_err,
        const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"capi.validation",
                None,
                c"invalid argument",
            )
        },
    )
}

/// # Safety
/// `prog` は有効な `KenProgram` を指し、各配列ポインタが対応する要素数分有効であること。
pub(super) unsafe fn program_to_ref<'a>(
    prog: *const KenProgram,
) -> Result<ProgramRef<'a>, KenError> {
    if prog.is_null() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"capi.validation",
                None,
                c"null program pointer",
            )
        });
    }
    let p = unsafe { &*prog };
    if p.inst_count == 0 || p.insts.is_null() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"capi.validation",
                None,
                c"invalid instructions slice",
            )
        });
    }
    if p.range_count > 0 && p.ranges.is_null() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"capi.validation",
                None,
                c"null ranges pointer with non-zero count",
            )
        });
    }
    if p.group_name_count > 0 && p.group_names.is_null() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"capi.validation",
                None,
                c"null group_names pointer with non-zero count",
            )
        });
    }
    if p.name_bytes_len > 0 && p.name_bytes.is_null() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"capi.validation",
                None,
                c"null name_bytes pointer with non-zero len",
            )
        });
    }
    let insts = unsafe { core::slice::from_raw_parts(p.insts, p.inst_count as usize) };
    let ranges = if p.range_count == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(p.ranges, p.range_count as usize) }
    };
    let group_names = if p.group_name_count == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(p.group_names, p.group_name_count as usize) }
    };
    let name_bytes = if p.name_bytes_len == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(p.name_bytes, p.name_bytes_len as usize) }
    };
    Ok(ProgramRef {
        insts,
        ranges,
        group_names,
        name_bytes,
        capture_count: p.capture_count,
    })
}

/// # Safety
/// `u.bytes` が `u.len` バイトの有効な UTF-8 を指していること（`u.len == 0` は `NULL` 許容）。
pub(super) unsafe fn utf8_to_str<'a>(u: KenUtf8) -> Result<&'a str, KenError> {
    if u.len == 0 {
        return Ok("");
    }
    if u.bytes.is_null() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"capi.validation",
                None,
                c"null UTF-8 pointer with non-zero len",
            )
        });
    }
    let bytes = unsafe { core::slice::from_raw_parts(u.bytes, u.len) };
    Ok(unsafe { core::str::from_utf8_unchecked(bytes) })
}
