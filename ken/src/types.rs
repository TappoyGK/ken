//! Ken の基本型・NFA 命令型・エラー型・アロケータ契約を定義する。
//!
//! 仕様の正本は `docs/spec.md`、`docs/program-format.md`、`docs/api.md` を参照する。

use core::ffi::CStr;
use core::ptr::NonNull;

/// 命令コード: 単一 Unicode スカラー値照合（`[prog.inst]`）。
pub const KEN_OP_CHAR: u8 = 0;
/// 命令コード: LF を除く任意の 1 スカラー値照合（`[prog.inst]`）。
pub const KEN_OP_ANY: u8 = 1;
/// 命令コード: 文字集合照合（`[prog.inst]`）。
pub const KEN_OP_CLASS: u8 = 2;
/// 命令コード: 優先順位付き分岐（`[prog.inst]`）。
pub const KEN_OP_SPLIT: u8 = 3;
/// 命令コード: 無条件ジャンプ（`[prog.inst]`）。
pub const KEN_OP_JUMP: u8 = 4;
/// 命令コード: キャプチャ位置記録（`[prog.inst]`）。
pub const KEN_OP_SAVE: u8 = 5;
/// 命令コード: 幅ゼロ表明（`[prog.inst]`）。
pub const KEN_OP_ASSERT: u8 = 6;
/// 命令コード: 受理（`[prog.inst]`）。
pub const KEN_OP_MATCH: u8 = 7;

/// `KEN_OP_CLASS` の肯定フラグ。
pub const KEN_CLASS_POSITIVE: u8 = 0;
/// `KEN_OP_CLASS` の否定フラグ。
pub const KEN_CLASS_NEGATED: u8 = 1;

/// `KEN_OP_SPLIT` で `pc + 1` を優先するフラグ（貪欲・左枝優先）。
pub const KEN_SPLIT_NEXT_FIRST: u8 = 0;
/// `KEN_OP_SPLIT` で `arg` を優先するフラグ（非貪欲）。
pub const KEN_SPLIT_ALT_FIRST: u8 = 1;

/// `KEN_OP_ASSERT` の入力先頭（`^`）フラグ。
pub const KEN_ASSERT_START: u8 = 0;
/// `KEN_OP_ASSERT` の入力末尾（`$`）フラグ。
pub const KEN_ASSERT_END: u8 = 1;
/// `KEN_OP_ASSERT` の行頭（`(?m:^)`）フラグ。
pub const KEN_ASSERT_LINE_START: u8 = 2;
/// `KEN_OP_ASSERT` の行末（`(?m:$)`）フラグ。
pub const KEN_ASSERT_LINE_END: u8 = 3;

/// 固定幅 8 バイトの NFA 命令（`[prog.inst]`）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KenInst {
    pub op: u8,
    pub flags: u8,
    pub aux: u16,
    pub arg: u32,
}

/// 文字集合の閉区間レンジ `[lo, hi]`（`[prog.class-normalized]`）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KenRange {
    pub lo: u32,
    pub hi: u32,
}

/// 名前付きキャプチャの対応表エントリ（`[prog.group-names]`）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KenGroupName {
    pub name_offset: u32,
    pub name_len: u16,
    pub group_index: u16,
}

/// コンパイル時の構造上限（`[limit.compile]`）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileLimits {
    pub max_depth: u32,
    pub max_insts: u32,
    pub max_captures: u16,
    pub max_ranges: u32,
    pub max_name_len: u16,
}

impl Default for CompileLimits {
    fn default() -> Self {
        Self {
            max_depth: 64,
            max_insts: 4096,
            max_captures: 64,
            max_ranges: 4096,
            max_name_len: 64,
        }
    }
}

/// 決定的な処理予算（`[budget.model]`）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub remaining: u64,
}

impl Budget {
    /// 指定した初期残量で予算を作成する。
    pub const fn new(remaining: u64) -> Self {
        Self { remaining }
    }

    /// 指定単位を消費する。残量不足なら残量を変更せず `BudgetExceeded` を返す。
    #[inline]
    pub(crate) fn consume(&mut self, units: u64) -> Result<(), KenError> {
        if self.remaining < units {
            return Err(const {
                KenError::new(
                    ErrorKind::BudgetExceeded,
                    c"budget.model",
                    None,
                    c"execution budget exceeded",
                )
            });
        }
        self.remaining -= units;
        Ok(())
    }
}

/// 入力バイト列上の UTF-8 文字境界範囲 `[begin, end)`（`[utf8.boundary]`）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub begin: usize,
    pub end: usize,
}

/// キャプチャスロット（`[capture.participation]`）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capture {
    pub participated: bool,
    pub span: Span,
}

impl Capture {
    /// 不参加キャプチャを作成する。
    pub const fn none() -> Self {
        Self {
            participated: false,
            span: Span { begin: 0, end: 0 },
        }
    }

    /// 参加済みキャプチャを作成する。
    pub const fn some(begin: usize, end: usize) -> Self {
        Self {
            participated: true,
            span: Span { begin, end },
        }
    }
}

/// エラー種別（`[error.kinds]`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    SyntaxError,
    InvalidUtf8,
    LimitExceeded,
    BudgetExceeded,
    OutOfMemory,
    InvalidArgument,
}

/// ゼロ確保で構築・返却する診断エラー（`[error.diagnostics]`・`[api.error-no-alloc]`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KenError {
    pub kind: ErrorKind,
    rule_id: &'static CStr,
    pub byte_offset: Option<usize>,
    message: &'static CStr,
}

impl KenError {
    /// 診断エラーを構築する。
    ///
    /// `rule_id` および `message` は有効な UTF-8 かつ NUL 終端済みの静的文字列でなければならない。
    pub const fn new(
        kind: ErrorKind,
        rule_id: &'static CStr,
        byte_offset: Option<usize>,
        message: &'static CStr,
    ) -> Self {
        assert!(rule_id.to_str().is_ok(), "rule_id must be valid UTF-8");
        assert!(message.to_str().is_ok(), "message must be valid UTF-8");
        Self {
            kind,
            rule_id,
            byte_offset,
            message,
        }
    }

    /// バイトオフセットを差し替えた診断エラーを返す。
    #[inline]
    pub const fn with_offset(mut self, byte_offset: Option<usize>) -> Self {
        self.byte_offset = byte_offset;
        self
    }

    /// 仕様規則 ID を UTF-8 文字列として返す。
    #[inline]
    pub const fn rule_id(&self) -> &'static str {
        // SAFETY: `KenError::new` で有効な UTF-8 であることを検証済み。
        unsafe { core::str::from_utf8_unchecked(self.rule_id.to_bytes()) }
    }

    /// 診断メッセージを UTF-8 文字列として返す。
    #[inline]
    pub const fn message(&self) -> &'static str {
        // SAFETY: `KenError::new` で有効な UTF-8 であることを検証済み。
        unsafe { core::str::from_utf8_unchecked(self.message.to_bytes()) }
    }

    /// 仕様規則 ID を NUL 終端の静的文字列として返す。
    #[inline]
    pub const fn rule_id_cstr(&self) -> &'static CStr {
        self.rule_id
    }

    /// 診断メッセージを NUL 終端の静的文字列として返す。
    #[inline]
    pub const fn message_cstr(&self) -> &'static CStr {
        self.message
    }
}

/// ホスト指定アロケータ（`[api.allocator]`）。
///
/// # Safety
/// - `alloc` が非 null を返す場合、`align` に整列した `size` バイト以上の読み書き可能な
///   独立領域を指し、対応する `dealloc` またはアリーナ回収まで有効でなければならない。
/// - `size == 0` の要求では `alloc`・`dealloc` を呼び出さない。
pub unsafe trait Allocator {
    fn alloc(&mut self, size: usize, align: usize) -> *mut u8;
    /// # Safety
    /// `ptr` はこのアロケータの `alloc(size, align)` が返した未解放の領域でなければならない。
    unsafe fn dealloc(&mut self, ptr: *mut u8, size: usize, align: usize);
}

/// 不変 NFA プログラムへの借用ビュー（`[prog.layout]`）。
#[derive(Clone, Copy, Debug)]
pub struct ProgramRef<'a> {
    pub insts: &'a [KenInst],
    pub ranges: &'a [KenRange],
    pub group_names: &'a [KenGroupName],
    pub name_bytes: &'a [u8],
    pub capture_count: u16,
}

/// アロケータの単一ブロック上に配置されたコンパイル済みプログラム。
#[derive(Debug)]
pub struct CompiledProgram {
    pub(crate) block: NonNull<u8>,
    pub(crate) block_size: usize,
    pub(crate) block_align: usize,
    pub(crate) insts_offset: usize,
    pub(crate) inst_count: u32,
    pub(crate) ranges_offset: usize,
    pub(crate) range_count: u32,
    pub(crate) group_names_offset: usize,
    pub(crate) group_name_count: u32,
    pub(crate) name_bytes_offset: usize,
    pub(crate) name_bytes_len: u32,
    pub(crate) capture_count: u16,
}

impl CompiledProgram {
    /// 検索器へ渡す不変ビューを取得する。
    pub fn as_ref(&self) -> ProgramRef<'_> {
        let base = self.block.as_ptr();
        // SAFETY: 各配列は `compile_into` で単一ブロック内に適切に整列・初期化済み。
        unsafe {
            let insts = core::slice::from_raw_parts(
                base.add(self.insts_offset).cast::<KenInst>(),
                self.inst_count as usize,
            );
            let ranges = if self.range_count == 0 {
                &[]
            } else {
                core::slice::from_raw_parts(
                    base.add(self.ranges_offset).cast::<KenRange>(),
                    self.range_count as usize,
                )
            };
            let group_names = if self.group_name_count == 0 {
                &[]
            } else {
                core::slice::from_raw_parts(
                    base.add(self.group_names_offset).cast::<KenGroupName>(),
                    self.group_name_count as usize,
                )
            };
            let name_bytes = if self.name_bytes_len == 0 {
                &[]
            } else {
                core::slice::from_raw_parts(
                    base.add(self.name_bytes_offset),
                    self.name_bytes_len as usize,
                )
            };
            ProgramRef {
                insts,
                ranges,
                group_names,
                name_bytes,
                capture_count: self.capture_count,
            }
        }
    }

    /// 確保元のアロケータで単一ブロックを解放する。
    ///
    /// # Safety
    /// `out_alloc` はこの `CompiledProgram` を確保したのと同一のアロケータでなければならない。
    pub unsafe fn destroy(self, out_alloc: &mut dyn Allocator) {
        if self.block_size > 0 {
            // SAFETY: 呼び出し側が同一アロケータであることを保証する。
            unsafe {
                out_alloc.dealloc(self.block.as_ptr(), self.block_size, self.block_align);
            }
        }
    }
}
