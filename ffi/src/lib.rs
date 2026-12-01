//! Ken C23 FFI 静的ライブラリ（`libken.a`）の最終成果物クレート。

#![no_std]

pub use ken::ffi::*;

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    unsafe extern "C" {
        fn abort() -> !;
    }
    // SAFETY: `libken.a` 内部で万一パニックへ到達した場合は
    // 診断を標準エラーへ出力せず即座にプロセスを終了する（`[error.diagnostics]`）。
    unsafe { abort() }
}

#[unsafe(no_mangle)]
extern "C" fn rust_eh_personality() {}
