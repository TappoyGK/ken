//! C23 FFI 検証・検索・反復カーソル API（`[capi.search]`）。

use core::ptr::NonNull;

use crate::program::{group_index, validate_program};
use crate::search::{Workspace, exec_search};
use crate::types::{Budget, Capture, Span};
use crate::utf8::{decode_valid_scalar, validate_utf8};

use super::{
    KenCError, KenCursor, KenProgram, KenStatus, KenUtf8, invalid_arg, program_to_ref, utf8_to_str,
    write_error,
};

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
