//! 不変 `ProgramRef` を C23 の `static const` 配列定義へ出力する（`[prog.c-static]`）。

use core::fmt;

use crate::program::validate_program;
use crate::types::{
    ErrorKind, KEN_OP_ANY, KEN_OP_ASSERT, KEN_OP_CHAR, KEN_OP_CLASS, KEN_OP_JUMP, KEN_OP_MATCH,
    KEN_OP_SAVE, KEN_OP_SPLIT, KenError, ProgramRef,
};

/// [`write_c_static`] の失敗要因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteCStaticError {
    /// 出力前の入力検証失敗（不正な `ProgramRef` または不正な C 識別子）。
    InvalidInput(KenError),
    /// 出力先 `core::fmt::Write` への書き込み失敗（部分出力が残り得る）。
    Fmt(fmt::Error),
}

impl From<fmt::Error> for WriteCStaticError {
    fn from(err: fmt::Error) -> Self {
        Self::Fmt(err)
    }
}

/// C23（ISO/IEC 9899:2024）の英字始まりキーワード一覧。
///
/// `_` 始まりのキーワード（`_BitInt` 等）および予約識別子は先頭文字規則で拒否する。
const C23_KEYWORDS: &[&str] = &[
    "alignas",
    "alignof",
    "auto",
    "bool",
    "break",
    "case",
    "char",
    "const",
    "constexpr",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "false",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "nullptr",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "static_assert",
    "struct",
    "switch",
    "thread_local",
    "true",
    "typedef",
    "typeof",
    "typeof_unqual",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
];

fn validate_c_ident(ident: &str) -> Result<(), KenError> {
    let bytes = ident.as_bytes();
    if bytes.is_empty() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"api.validation",
                None,
                c"C identifier must not be empty",
            )
        });
    }
    if !bytes[0].is_ascii_alphabetic() {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"api.validation",
                None,
                c"C identifier must start with an ASCII letter",
            )
        });
    }
    let mut prev_underscore = false;
    for &b in &bytes[1..] {
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidArgument,
                    c"api.validation",
                    None,
                    c"C identifier contains invalid character",
                )
            });
        }
        if b == b'_' {
            if prev_underscore {
                return Err(const {
                    KenError::new(
                        ErrorKind::InvalidArgument,
                        c"api.validation",
                        None,
                        c"C identifier must not contain double underscore",
                    )
                });
            }
            prev_underscore = true;
        } else {
            prev_underscore = false;
        }
    }
    if bytes[bytes.len() - 1] == b'_' {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"api.validation",
                None,
                c"C identifier must not end with underscore",
            )
        });
    }
    if C23_KEYWORDS.contains(&ident) {
        return Err(const {
            KenError::new(
                ErrorKind::InvalidArgument,
                c"api.validation",
                None,
                c"C identifier must not be a C23 keyword",
            )
        });
    }
    Ok(())
}

const fn op_c_name(op: u8) -> &'static str {
    match op {
        KEN_OP_CHAR => "KEN_OP_CHAR",
        KEN_OP_ANY => "KEN_OP_ANY",
        KEN_OP_CLASS => "KEN_OP_CLASS",
        KEN_OP_SPLIT => "KEN_OP_SPLIT",
        KEN_OP_JUMP => "KEN_OP_JUMP",
        KEN_OP_SAVE => "KEN_OP_SAVE",
        KEN_OP_ASSERT => "KEN_OP_ASSERT",
        KEN_OP_MATCH => "KEN_OP_MATCH",
        _ => unreachable!(),
    }
}

/// 不変 `ProgramRef` を C23 の `static const` 配列と `KenProgram` 定義として決定的に出力する（`[prog.c-static]`）。
///
/// 入力検証（`validate_program` および `ident` 検証）は最初の書き込み前に完了し、
/// 失敗時は何も出力せず [`WriteCStaticError::InvalidInput`] を返す。
/// 要素数 0 の表（`ranges`・`group_names`・`name_bytes`）は配列を出さず `nullptr` と `0U` で初期化し、
/// キャプチャ総数は固定長配列サイズや `static_assert` に使える `static constexpr uint16_t <ident>_capture_count` として併設する。
pub fn write_c_static<W: fmt::Write + ?Sized>(
    prog: ProgramRef<'_>,
    ident: &str,
    out: &mut W,
) -> Result<(), WriteCStaticError> {
    validate_program(prog).map_err(WriteCStaticError::InvalidInput)?;
    validate_c_ident(ident).map_err(WriteCStaticError::InvalidInput)?;

    writeln!(out, "static const KenInst {ident}_insts[] = {{")?;
    for inst in prog.insts {
        writeln!(
            out,
            "    {{ {}, {}, {}, {}U }},",
            op_c_name(inst.op),
            inst.flags,
            inst.aux,
            inst.arg
        )?;
    }
    writeln!(out, "}};")?;

    if !prog.ranges.is_empty() {
        writeln!(out, "static const KenRange {ident}_ranges[] = {{")?;
        for r in prog.ranges {
            writeln!(out, "    {{ 0x{:04X}U, 0x{:04X}U }},", r.lo, r.hi)?;
        }
        writeln!(out, "}};")?;
    }

    if !prog.group_names.is_empty() {
        writeln!(out, "static const KenGroupName {ident}_group_names[] = {{")?;
        for gn in prog.group_names {
            writeln!(
                out,
                "    {{ {}U, {}, {} }},",
                gn.name_offset, gn.name_len, gn.group_index
            )?;
        }
        writeln!(out, "}};")?;
    }

    if !prog.name_bytes.is_empty() {
        writeln!(out, "static const uint8_t {ident}_name_bytes[] = {{")?;
        for chunk in prog.name_bytes.chunks(12) {
            out.write_str("   ")?;
            for &b in chunk {
                write!(out, " 0x{b:02X}U,")?;
            }
            out.write_str("\n")?;
        }
        writeln!(out, "}};")?;
    }

    writeln!(
        out,
        "static constexpr uint16_t {ident}_capture_count = {}U;",
        prog.capture_count
    )?;
    writeln!(out, "static const KenProgram {ident} = {{")?;
    writeln!(out, "    .insts = {ident}_insts,")?;
    writeln!(out, "    .inst_count = {}U,", prog.insts.len())?;
    if prog.ranges.is_empty() {
        writeln!(out, "    .ranges = nullptr,")?;
        writeln!(out, "    .range_count = 0U,")?;
    } else {
        writeln!(out, "    .ranges = {ident}_ranges,")?;
        writeln!(out, "    .range_count = {}U,", prog.ranges.len())?;
    }
    if prog.group_names.is_empty() {
        writeln!(out, "    .group_names = nullptr,")?;
        writeln!(out, "    .group_name_count = 0U,")?;
    } else {
        writeln!(out, "    .group_names = {ident}_group_names,")?;
        writeln!(out, "    .group_name_count = {}U,", prog.group_names.len())?;
    }
    if prog.name_bytes.is_empty() {
        writeln!(out, "    .name_bytes = nullptr,")?;
        writeln!(out, "    .name_bytes_len = 0U,")?;
    } else {
        writeln!(out, "    .name_bytes = {ident}_name_bytes,")?;
        writeln!(out, "    .name_bytes_len = {}U,", prog.name_bytes.len())?;
    }
    writeln!(out, "    .capture_count = {ident}_capture_count,")?;
    writeln!(out, "}};")?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{KEN_OP_CHAR, KEN_OP_MATCH, KenInst};

    struct FixedBuf<const N: usize> {
        buf: [u8; N],
        len: usize,
    }

    impl<const N: usize> FixedBuf<N> {
        const fn new() -> Self {
            Self {
                buf: [0; N],
                len: 0,
            }
        }

        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.buf[..self.len]).unwrap()
        }
    }

    impl<const N: usize> fmt::Write for FixedBuf<N> {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let bytes = s.as_bytes();
            if self.len + bytes.len() > N {
                return Err(fmt::Error);
            }
            self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
            Ok(())
        }
    }

    fn minimal_prog() -> ProgramRef<'static> {
        static INSTS: [KenInst; 2] = [
            KenInst {
                op: KEN_OP_CHAR,
                flags: 0,
                aux: 0,
                arg: 'a' as u32,
            },
            KenInst {
                op: KEN_OP_MATCH,
                flags: 0,
                aux: 0,
                arg: 0,
            },
        ];
        ProgramRef {
            insts: &INSTS,
            ranges: &[],
            group_names: &[],
            name_bytes: &[],
            capture_count: 1,
        }
    }

    #[test]
    fn invalid_inputs_write_nothing() {
        let prog = minimal_prog();
        for bad_ident in [
            "", "_foo", "__foo", "1abc", "a__b", "a_", "a-b", "static", "nullptr",
        ] {
            let mut out = FixedBuf::<256>::new();
            let err = write_c_static(prog, bad_ident, &mut out).unwrap_err();
            assert!(
                matches!(err, WriteCStaticError::InvalidInput(_)),
                "ident={bad_ident}"
            );
            assert_eq!(out.len, 0, "ident={bad_ident} must not write anything");
        }

        let bad_prog = ProgramRef {
            insts: &[],
            ranges: &[],
            group_names: &[],
            name_bytes: &[],
            capture_count: 1,
        };
        let mut out = FixedBuf::<256>::new();
        let err = write_c_static(bad_prog, "pat0", &mut out).unwrap_err();
        assert!(matches!(err, WriteCStaticError::InvalidInput(_)));
        assert_eq!(out.len, 0);
    }

    #[test]
    fn fmt_error_is_distinct_from_invalid_input() {
        let prog = minimal_prog();
        let mut small = FixedBuf::<16>::new();
        let err = write_c_static(prog, "pat0", &mut small).unwrap_err();
        assert_eq!(err, WriteCStaticError::Fmt(fmt::Error));
    }

    #[test]
    fn empty_tables_emit_nullptr_and_constexpr_capture_count_deterministically() {
        let prog = minimal_prog();
        let mut out1 = FixedBuf::<1024>::new();
        let mut out2 = FixedBuf::<1024>::new();
        write_c_static(prog, "pat0", &mut out1).unwrap();
        write_c_static(prog, "pat0", &mut out2).unwrap();
        assert_eq!(out1.as_str(), out2.as_str());
        assert!(
            out1.as_str()
                .contains("static constexpr uint16_t pat0_capture_count = 1U;")
        );
        assert!(out1.as_str().contains(".ranges = nullptr,"));
        assert!(out1.as_str().contains(".group_names = nullptr,"));
        assert!(out1.as_str().contains(".name_bytes = nullptr,"));
        assert!(
            out1.as_str()
                .contains(".capture_count = pat0_capture_count,")
        );
        assert!(!out1.as_str().contains("pat0_ranges"));
        assert!(!out1.as_str().contains("pat0_group_names"));
        assert!(!out1.as_str().contains("pat0_name_bytes"));
    }
}
