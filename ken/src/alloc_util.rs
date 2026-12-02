//! ホスト指定アロケータ上で動作する最小限の自前ベクタとアライン計算。
//!
//! 暗黙のシステムヒープ確保を行わない（`[api.allocator]`）。

use core::mem::{align_of, size_of};
use core::ptr::{self, NonNull};

use crate::types::{Allocator, ErrorKind, KenError};

/// `offset` を `align`（2 のべき乗）へ切り上げる。オーバーフロー時は `None`。
#[inline]
pub(crate) fn align_up(offset: usize, align: usize) -> Option<usize> {
    let mask = align.checked_sub(1)?;
    offset.checked_add(mask).map(|v| v & !mask)
}

/// ホスト指定アロケータ上で要素を保持する `Copy` 型向け動的配列。
pub(crate) struct RawVec<T: Copy> {
    ptr: NonNull<T>,
    len: usize,
    cap: usize,
}

impl<T: Copy> RawVec<T> {
    pub(crate) const fn new() -> Self {
        Self {
            ptr: NonNull::dangling(),
            len: 0,
            cap: 0,
        }
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub(crate) fn as_slice(&self) -> &[T] {
        if self.len == 0 {
            &[]
        } else {
            // SAFETY: `0..self.len` は初期化済み。
            unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
        }
    }

    #[inline]
    pub(crate) fn as_mut_slice(&mut self) -> &mut [T] {
        if self.len == 0 {
            &mut []
        } else {
            // SAFETY: `0..self.len` は初期化済みで排他借用中。
            unsafe { core::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
        }
    }

    pub(crate) fn push(&mut self, alloc: &mut dyn Allocator, value: T) -> Result<(), KenError> {
        if self.len == self.cap {
            self.grow(alloc)?;
        }
        // SAFETY: `self.len < self.cap` が保証されている。
        unsafe {
            self.ptr.as_ptr().add(self.len).write(value);
        }
        self.len += 1;
        Ok(())
    }

    pub(crate) fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        // SAFETY: `self.len` は直前まで初期化済み。
        Some(unsafe { self.ptr.as_ptr().add(self.len).read() })
    }

    pub(crate) fn last(&self) -> Option<&T> {
        self.as_slice().last()
    }

    pub(crate) fn truncate(&mut self, new_len: usize) {
        if new_len < self.len {
            self.len = new_len;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    pub(crate) fn extend_from_slice(
        &mut self,
        alloc: &mut dyn Allocator,
        items: &[T],
    ) -> Result<(), KenError> {
        for &item in items {
            self.push(alloc, item)?;
        }
        Ok(())
    }

    fn grow(&mut self, alloc: &mut dyn Allocator) -> Result<(), KenError> {
        let elem_size = size_of::<T>();
        if elem_size == 0 {
            self.cap = usize::MAX;
            return Ok(());
        }
        let new_cap = if self.cap == 0 {
            8usize
        } else {
            self.cap.checked_mul(2).ok_or(
                const {
                    KenError::new(
                        ErrorKind::OutOfMemory,
                        c"api.allocator",
                        None,
                        c"vector capacity overflow",
                    )
                },
            )?
        };
        let new_bytes = new_cap.checked_mul(elem_size).ok_or(
            const {
                KenError::new(
                    ErrorKind::OutOfMemory,
                    c"api.allocator",
                    None,
                    c"allocation size overflow",
                )
            },
        )?;
        let align = align_of::<T>();
        let raw = alloc.alloc(new_bytes, align);
        let new_ptr = NonNull::new(raw.cast::<T>()).ok_or(
            const {
                KenError::new(
                    ErrorKind::OutOfMemory,
                    c"api.allocator",
                    None,
                    c"allocator returned null",
                )
            },
        )?;
        if self.len > 0 {
            // SAFETY: 旧領域と新領域は独立で、どちらも `self.len` 要素分有効。
            unsafe {
                ptr::copy_nonoverlapping(self.ptr.as_ptr(), new_ptr.as_ptr(), self.len);
            }
        }
        if self.cap > 0 {
            let old_bytes = self.cap * elem_size;
            // SAFETY: `self.ptr` は同一アロケータから確保された領域。
            unsafe {
                alloc.dealloc(self.ptr.as_ptr().cast::<u8>(), old_bytes, align);
            }
        }
        self.ptr = new_ptr;
        self.cap = new_cap;
        Ok(())
    }

    /// 確保元アロケータへバッファを返却する。
    pub(crate) fn free(mut self, alloc: &mut dyn Allocator) {
        let elem_size = size_of::<T>();
        if self.cap > 0 && elem_size > 0 {
            let bytes = self.cap * elem_size;
            let align = align_of::<T>();
            // SAFETY: `self.ptr` は同一アロケータから確保された領域。
            unsafe {
                alloc.dealloc(self.ptr.as_ptr().cast::<u8>(), bytes, align);
            }
        }
        self.ptr = NonNull::dangling();
        self.len = 0;
        self.cap = 0;
    }
}
