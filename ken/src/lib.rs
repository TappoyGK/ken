//! Ken: UTF-8 専用の小さな Thompson NFA 正規表現ライブラリ。
//!
//! 仕様の正本は `docs/spec.md`、`docs/program-format.md`、`docs/api.md` を参照する。

#![no_std]

mod alloc_util;
mod c_static;
mod compile;
#[doc(hidden)]
pub mod ffi;
mod program;
mod search;
mod types;
mod utf8;

pub use c_static::{WriteCStaticError, write_c_static};
pub use compile::compile_into;
pub use program::{group_index, validate_program};
pub use search::{Cursor, Workspace, captures, find, full_match, is_match};
pub use types::{
    Allocator, Budget, Capture, CompileLimits, CompiledProgram, ErrorKind, KEN_ASSERT_END,
    KEN_ASSERT_LINE_END, KEN_ASSERT_LINE_START, KEN_ASSERT_START, KEN_CLASS_NEGATED,
    KEN_CLASS_POSITIVE, KEN_OP_ANY, KEN_OP_ASSERT, KEN_OP_CHAR, KEN_OP_CLASS, KEN_OP_JUMP,
    KEN_OP_MATCH, KEN_OP_SAVE, KEN_OP_SPLIT, KEN_SPLIT_ALT_FIRST, KEN_SPLIT_NEXT_FIRST, KenError,
    KenGroupName, KenInst, KenRange, ProgramRef, Span,
};
pub use utf8::validate_utf8;
