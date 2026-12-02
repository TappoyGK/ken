//! Thompson NFA（PikeVM）検索器および非重複反復検索（`[match.*]`・`[capture.*]`）。
//!
//! `Workspace` 初期化後は動的メモリ確保を一切行わない（`[api.workspace-no-alloc]`）。

mod vm;
mod workspace;

use crate::types::{Budget, Capture, ErrorKind, KenError, ProgramRef, Span};
use crate::utf8::decode_valid_scalar;

pub(crate) use vm::exec_search;
pub use workspace::Workspace;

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
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"api.validation",
                None,
                c"capture output slice too small",
            )
        });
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
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"api.validation",
                    None,
                    c"capture output slice too small",
                )
            });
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
