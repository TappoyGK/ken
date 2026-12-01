//! C23 FFI 実装（`docs/api.md` §3）。
//!
//! 公開識別子は `ken_`（関数）・`Ken`（型）・`KEN_`（定数・列挙子）で始める。

use core::ffi::c_char;
use core::ptr::NonNull;

use crate::compile::compile_into;
use crate::program::{group_index, validate_program};
use crate::search::{Workspace, exec_search};
use crate::types::{
    Allocator, Budget, Capture, CompileLimits, ErrorKind, KenError, KenGroupName, KenInst,
    KenRange, ProgramRef, Span,
};
use crate::utf8::{decode_valid_scalar, validate_utf8};

/// C23 FFI 状態コード（`docs/api.md` §3.1）。
#[repr(C)]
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

struct CAllocAdapter {
    raw: KenAllocator,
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

fn rule_id_cstr(rule_id: &str) -> *const c_char {
    match rule_id {
        "utf8.only" => c"utf8.only".as_ptr(),
        "escape.common" => c"escape.common".as_ptr(),
        "escape.unknown" => c"escape.unknown".as_ptr(),
        "syntax.group" => c"syntax.group".as_ptr(),
        "syntax.unmatched-delim" => c"syntax.unmatched-delim".as_ptr(),
        "syntax.quantifier" => c"syntax.quantifier".as_ptr(),
        "class.syntax" => c"class.syntax".as_ptr(),
        "class.named" => c"class.named".as_ptr(),
        "limit.compile" => c"limit.compile".as_ptr(),
        "budget.model" => c"budget.model".as_ptr(),
        "prog.invariants" => c"prog.invariants".as_ptr(),
        "prog.class-normalized" => c"prog.class-normalized".as_ptr(),
        "prog.group-names" => c"prog.group-names".as_ptr(),
        "api.allocator" => c"api.allocator".as_ptr(),
        "api.validation" => c"api.validation".as_ptr(),
        "api.workspace-no-alloc" => c"api.workspace-no-alloc".as_ptr(),
        "capi.validation" => c"capi.validation".as_ptr(),
        _ => c"error.kinds".as_ptr(),
    }
}

fn write_error(out_err: *mut KenCError, err: KenError) -> KenStatus {
    let status = error_kind_to_status(err.kind);
    if !out_err.is_null() {
        let msg = match err.kind {
            ErrorKind::SyntaxError => c"pattern syntax error".as_ptr(),
            ErrorKind::InvalidUtf8 => c"invalid UTF-8 input".as_ptr(),
            ErrorKind::LimitExceeded => c"compile limit exceeded".as_ptr(),
            ErrorKind::BudgetExceeded => c"execution budget exceeded".as_ptr(),
            ErrorKind::OutOfMemory => c"out of memory".as_ptr(),
            ErrorKind::InvalidArgument => c"invalid argument".as_ptr(),
        };
        // SAFETY: 呼び出し側が有効な `out_err` ポインタを渡している。
        unsafe {
            out_err.write(KenCError {
                status,
                rule_id: rule_id_cstr(err.rule_id),
                message: msg,
                has_offset: err.byte_offset.is_some(),
                byte_offset: err.byte_offset.unwrap_or(0),
            });
        }
    }
    status
}

fn invalid_arg(out_err: *mut KenCError) -> KenStatus {
    write_error(
        out_err,
        KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "invalid argument",
        ),
    )
}

/// # Safety
/// `prog` は有効な `KenProgram` を指し、各配列ポインタが対応する要素数分有効であること。
unsafe fn program_to_ref<'a>(prog: *const KenProgram) -> Result<ProgramRef<'a>, KenError> {
    if prog.is_null() {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "null program pointer",
        ));
    }
    let p = unsafe { &*prog };
    if p.inst_count == 0 || p.insts.is_null() {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "invalid instructions slice",
        ));
    }
    if p.range_count > 0 && p.ranges.is_null() {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "null ranges pointer with non-zero count",
        ));
    }
    if p.group_name_count > 0 && p.group_names.is_null() {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "null group_names pointer with non-zero count",
        ));
    }
    if p.name_bytes_len > 0 && p.name_bytes.is_null() {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "null name_bytes pointer with non-zero len",
        ));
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
unsafe fn utf8_to_str<'a>(u: KenUtf8) -> Result<&'a str, KenError> {
    if u.len == 0 {
        return Ok("");
    }
    if u.bytes.is_null() {
        return Err(KenError::new(
            ErrorKind::InvalidArgument,
            "capi.validation",
            None,
            "null UTF-8 pointer with non-zero len",
        ));
    }
    let bytes = unsafe { core::slice::from_raw_parts(u.bytes, u.len) };
    Ok(unsafe { core::str::from_utf8_unchecked(bytes) })
}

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

/// 任意のバイト列を UTF-8 として検証する（`[capi.search]`）。
///
/// # Safety
/// `len > 0` のとき `bytes` は `len` バイト読み取り可能であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_utf8_validate(
    bytes: *const u8,
    len: usize,
    budget: *mut Budget,
    out_utf8: *mut KenUtf8,
    out_err: *mut KenCError,
) -> KenStatus {
    if budget.is_null() || out_utf8.is_null() || (len > 0 && bytes.is_null()) {
        return invalid_arg(out_err);
    }
    let slice = if len == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(bytes, len) }
    };
    let b = unsafe { &mut *budget };
    match validate_utf8(slice, b) {
        Ok(_) => {
            unsafe {
                out_utf8.write(KenUtf8 { bytes, len });
            }
            KenStatus::Match
        }
        Err(e) => write_error(out_err, e),
    }
}

/// `KenProgram` の整合性を検証する（`[capi.search]`）。
///
/// # Safety
/// `prog` が指す各配列が対応する要素数分有効であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_program_validate(
    prog: *const KenProgram,
    out_err: *mut KenCError,
) -> KenStatus {
    let pref = match unsafe { program_to_ref(prog) } {
        Ok(p) => p,
        Err(e) => return write_error(out_err, e),
    };
    match validate_program(pref) {
        Ok(()) => KenStatus::Match,
        Err(e) => write_error(out_err, e),
    }
}

/// `KenWorkspace` に必要なバイト数を返す。不正な `prog` の場合は `0` を返す。
///
/// # Safety
/// `prog` は有効な `KenProgram` を指すこと。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_workspace_size(prog: *const KenProgram, with_captures: bool) -> usize {
    let Ok(pref) = (unsafe { program_to_ref(prog) }) else {
        return 0;
    };
    Workspace::required_bytes(pref, with_captures).unwrap_or(0)
}

/// `KenWorkspace` に必要なアラインメントを返す。
#[unsafe(no_mangle)]
pub extern "C" fn ken_workspace_align() -> usize {
    Workspace::required_align()
}

/// 呼び出し側提供バッファ上に `KenWorkspace` を初期化する（`[capi.search]`）。
///
/// # Safety
/// `buf` は `buf_len` バイトの書き込み可能な有効領域を指すこと。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_workspace_init(
    prog: *const KenProgram,
    with_captures: bool,
    buf: *mut core::ffi::c_void,
    buf_len: usize,
    out_ws: *mut *mut Workspace,
    out_err: *mut KenCError,
) -> KenStatus {
    if buf.is_null() || out_ws.is_null() {
        return invalid_arg(out_err);
    }
    let pref = match unsafe { program_to_ref(prog) } {
        Ok(p) => p,
        Err(e) => return write_error(out_err, e),
    };
    let nn = NonNull::new(buf.cast::<u8>()).unwrap();
    match unsafe { Workspace::init_raw(pref, with_captures, nn, buf_len) } {
        Ok(ws) => {
            unsafe { out_ws.write(ws.as_ptr()) };
            KenStatus::Match
        }
        Err(e) => write_error(out_err, e),
    }
}

/// 部分一致の有無を調べる（`[capi.search]`）。
///
/// # Safety
/// 各ポインタ引数が有効であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_is_match(
    prog: *const KenProgram,
    ws: *mut Workspace,
    input: KenUtf8,
    budget: *mut Budget,
    out_err: *mut KenCError,
) -> KenStatus {
    if ws.is_null() || budget.is_null() {
        return invalid_arg(out_err);
    }
    let pref = match unsafe { program_to_ref(prog) } {
        Ok(p) => p,
        Err(e) => return write_error(out_err, e),
    };
    let text = match unsafe { utf8_to_str(input) } {
        Ok(s) => s,
        Err(e) => return write_error(out_err, e),
    };
    let mut caps = [Capture::none(); 1];
    match exec_search(
        pref,
        unsafe { &mut *ws },
        text,
        0,
        false,
        false,
        unsafe { &mut *budget },
        &mut caps,
    ) {
        Ok(true) => KenStatus::Match,
        Ok(false) => KenStatus::NoMatch,
        Err(e) => write_error(out_err, e),
    }
}

/// 全体一致の有無を調べる（`[capi.search]`）。
///
/// # Safety
/// 各ポインタ引数が有効であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_full_match(
    prog: *const KenProgram,
    ws: *mut Workspace,
    input: KenUtf8,
    budget: *mut Budget,
    out_err: *mut KenCError,
) -> KenStatus {
    if ws.is_null() || budget.is_null() {
        return invalid_arg(out_err);
    }
    let pref = match unsafe { program_to_ref(prog) } {
        Ok(p) => p,
        Err(e) => return write_error(out_err, e),
    };
    let text = match unsafe { utf8_to_str(input) } {
        Ok(s) => s,
        Err(e) => return write_error(out_err, e),
    };
    let mut caps = [Capture::none(); 1];
    match exec_search(
        pref,
        unsafe { &mut *ws },
        text,
        0,
        true,
        false,
        unsafe { &mut *budget },
        &mut caps,
    ) {
        Ok(true) => KenStatus::Match,
        Ok(false) => KenStatus::NoMatch,
        Err(e) => write_error(out_err, e),
    }
}

/// 最左優先の最初の一致範囲を返す（`[capi.search]`）。
///
/// # Safety
/// 各ポインタ引数が有効であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_find(
    prog: *const KenProgram,
    ws: *mut Workspace,
    input: KenUtf8,
    budget: *mut Budget,
    out_span: *mut Span,
    out_err: *mut KenCError,
) -> KenStatus {
    if ws.is_null() || budget.is_null() || out_span.is_null() {
        return invalid_arg(out_err);
    }
    let pref = match unsafe { program_to_ref(prog) } {
        Ok(p) => p,
        Err(e) => return write_error(out_err, e),
    };
    let text = match unsafe { utf8_to_str(input) } {
        Ok(s) => s,
        Err(e) => return write_error(out_err, e),
    };
    let mut caps = [Capture::none(); 1];
    match exec_search(
        pref,
        unsafe { &mut *ws },
        text,
        0,
        false,
        false,
        unsafe { &mut *budget },
        &mut caps,
    ) {
        Ok(true) => {
            unsafe { out_span.write(caps[0].span) };
            KenStatus::Match
        }
        Ok(false) => KenStatus::NoMatch,
        Err(e) => write_error(out_err, e),
    }
}

/// 最左優先の最初の一致全体と全キャプチャグループを返す（`[capi.search]`）。
///
/// # Safety
/// `out_caps` は `cap_len` 要素以上書き込み可能であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_captures(
    prog: *const KenProgram,
    ws: *mut Workspace,
    input: KenUtf8,
    budget: *mut Budget,
    out_caps: *mut Capture,
    cap_len: usize,
    out_err: *mut KenCError,
) -> KenStatus {
    if ws.is_null() || budget.is_null() || out_caps.is_null() {
        return invalid_arg(out_err);
    }
    let pref = match unsafe { program_to_ref(prog) } {
        Ok(p) => p,
        Err(e) => return write_error(out_err, e),
    };
    if cap_len < usize::from(pref.capture_count) {
        return invalid_arg(out_err);
    }
    let text = match unsafe { utf8_to_str(input) } {
        Ok(s) => s,
        Err(e) => return write_error(out_err, e),
    };
    let caps_slice = unsafe { core::slice::from_raw_parts_mut(out_caps, cap_len) };
    match exec_search(
        pref,
        unsafe { &mut *ws },
        text,
        0,
        false,
        true,
        unsafe { &mut *budget },
        caps_slice,
    ) {
        Ok(true) => KenStatus::Match,
        Ok(false) => KenStatus::NoMatch,
        Err(e) => write_error(out_err, e),
    }
}

/// 名前付きキャプチャのグループ番号を解決する（`[capi.search]`）。
///
/// # Safety
/// `prog`・`out_index`・`name`（`name_len > 0` のとき）が有効であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_group_index(
    prog: *const KenProgram,
    name: *const u8,
    name_len: usize,
    out_index: *mut u16,
) -> bool {
    if out_index.is_null() || (name_len > 0 && name.is_null()) {
        return false;
    }
    let Ok(pref) = (unsafe { program_to_ref(prog) }) else {
        return false;
    };
    let slice = if name_len == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(name, name_len) }
    };
    let Ok(name_str) = core::str::from_utf8(slice) else {
        return false;
    };
    match group_index(pref, name_str) {
        Some(idx) => {
            unsafe { out_index.write(idx as u16) };
            true
        }
        None => false,
    }
}

/// 反復検索カーソルを初期化する（`[capi.search]`）。
///
/// # Safety
/// `cursor` は有効な書き込み先を指すこと。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_cursor_init(
    cursor: *mut KenCursor,
    prog: *const KenProgram,
    input: KenUtf8,
) {
    if cursor.is_null() {
        return;
    }
    unsafe {
        cursor.write(KenCursor {
            prog,
            input,
            pos: 0,
            done: false,
        });
    }
}

/// 反復検索カーソルを 1 件進める（`[capi.search]`）。
///
/// # Safety
/// `cursor`・`ws`・`budget`・`out_caps`（`cap_len` 要素）が有効であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ken_cursor_next(
    cursor: *mut KenCursor,
    ws: *mut Workspace,
    budget: *mut Budget,
    out_caps: *mut Capture,
    cap_len: usize,
    out_err: *mut KenCError,
) -> KenStatus {
    if cursor.is_null() || ws.is_null() || budget.is_null() || out_caps.is_null() || cap_len == 0 {
        return invalid_arg(out_err);
    }
    let cur = unsafe { &mut *cursor };
    let pref = match unsafe { program_to_ref(cur.prog) } {
        Ok(p) => p,
        Err(e) => return write_error(out_err, e),
    };
    if cap_len < usize::from(pref.capture_count) {
        return invalid_arg(out_err);
    }
    if cur.done {
        return KenStatus::NoMatch;
    }
    let text = match unsafe { utf8_to_str(cur.input) } {
        Ok(s) => s,
        Err(e) => return write_error(out_err, e),
    };
    let caps_slice = unsafe { core::slice::from_raw_parts_mut(out_caps, cap_len) };
    let want_captures = usize::from(pref.capture_count) > 1;
    let res = exec_search(
        pref,
        unsafe { &mut *ws },
        text,
        cur.pos,
        false,
        want_captures,
        unsafe { &mut *budget },
        caps_slice,
    );
    match res {
        Ok(false) => {
            cur.done = true;
            KenStatus::NoMatch
        }
        Ok(true) => {
            let span = caps_slice[0].span;
            if span.begin < span.end {
                cur.pos = span.end;
            } else if span.end < text.len() {
                let (_, char_len) = decode_valid_scalar(&text.as_bytes()[span.end..]);
                cur.pos = span.end + char_len;
            } else {
                cur.done = true;
            }
            KenStatus::Match
        }
        Err(e) => write_error(out_err, e),
    }
}
