//! UTF-8 の妥当性検証とスカラー値復号（`[utf8.only]`・`[utf8.scalar]`）。

use crate::types::{Budget, ErrorKind, KenError};

/// 任意のバイト列を `[utf8.only]` に従って検証し、有効な `&str` を返す。
///
/// 入力バイト長分の予算を消費する（`[budget.model]`）。
pub fn validate_utf8<'a>(bytes: &'a [u8], budget: &mut Budget) -> Result<&'a str, KenError> {
    let mut i = 0usize;
    while i < bytes.len() {
        let first = bytes[i];
        let (count, min_cp, mut cp): (usize, u32, u32) = if first < 0x80 {
            (1, 0, u32::from(first))
        } else if (0xC2..=0xDF).contains(&first) {
            (2, 0x80, u32::from(first & 0x1F))
        } else if (0xE0..=0xEF).contains(&first) {
            (3, 0x800, u32::from(first & 0x0F))
        } else if (0xF0..=0xF4).contains(&first) {
            (4, 0x10000, u32::from(first & 0x07))
        } else {
            budget.consume(1)?;
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidUtf8,
                    c"utf8.only",
                    None,
                    c"invalid UTF-8 leading byte",
                )
            }
            .with_offset(Some(i)));
        };

        let avail = bytes.len() - i;
        let step = if avail < count { avail } else { count };
        budget.consume(step as u64)?;

        if avail < count {
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidUtf8,
                    c"utf8.only",
                    None,
                    c"truncated UTF-8 sequence",
                )
            }
            .with_offset(Some(i)));
        }

        for k in 1..count {
            let b = bytes[i + k];
            if (b & 0xC0) != 0x80 {
                return Err(const {
                    KenError::new(
                        ErrorKind::InvalidUtf8,
                        c"utf8.only",
                        None,
                        c"invalid UTF-8 continuation byte",
                    )
                }
                .with_offset(Some(i)));
            }
            cp = (cp << 6) | u32::from(b & 0x3F);
        }

        if cp < min_cp || (0xD800..=0xDFFF).contains(&cp) || cp > 0x10FFFF {
            return Err(const {
                KenError::new(
                    ErrorKind::InvalidUtf8,
                    c"utf8.only",
                    None,
                    c"invalid Unicode scalar value in UTF-8",
                )
            }
            .with_offset(Some(i)));
        }

        i += count;
    }

    // SAFETY: 全バイトを厳密な UTF-8 規則で検証済み。
    Ok(unsafe { core::str::from_utf8_unchecked(bytes) })
}

/// 有効な UTF-8 バイト列の先頭から 1 Unicode スカラー値とそのバイト長を復号する。
#[inline]
pub(crate) fn decode_valid_scalar(bytes: &[u8]) -> (u32, usize) {
    let b0 = bytes[0];
    if b0 < 0x80 {
        return (u32::from(b0), 1);
    }
    if b0 < 0xE0 {
        let cp = (u32::from(b0 & 0x1F) << 6) | u32::from(bytes[1] & 0x3F);
        return (cp, 2);
    }
    if b0 < 0xF0 {
        let cp = (u32::from(b0 & 0x0F) << 12)
            | (u32::from(bytes[1] & 0x3F) << 6)
            | u32::from(bytes[2] & 0x3F);
        return (cp, 3);
    }
    let cp = (u32::from(b0 & 0x07) << 18)
        | (u32::from(bytes[1] & 0x3F) << 12)
        | (u32::from(bytes[2] & 0x3F) << 6)
        | u32::from(bytes[3] & 0x3F);
    (cp, 4)
}
