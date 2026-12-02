//! C23 統合テスト（`ffi_c23.rs`・`c_static_roundtrip.rs`）で共有する C コンパイラ起動補助。

use std::ffi::OsString;
use std::process::Command;
use std::sync::OnceLock;

/// 環境変数 `CC` が空でなく設定されていればそのコンパイラを、それ以外は `clang` を返す。
fn c_compiler() -> OsString {
    match std::env::var_os("CC") {
        Some(cc) if !cc.is_empty() => cc,
        _ => OsString::from("clang"),
    }
}

#[cfg(target_os = "macos")]
fn macos_sdk_path() -> &'static str {
    static SDK_PATH: OnceLock<String> = OnceLock::new();
    SDK_PATH.get_or_init(|| {
        let output = Command::new("xcrun")
            .args(["--sdk", "macosx", "--show-sdk-path"])
            .output()
            .expect("run xcrun --sdk macosx --show-sdk-path");
        assert!(
            output.status.success(),
            "xcrun --sdk macosx --show-sdk-path failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let path = String::from_utf8(output.stdout)
            .expect("valid UTF-8 SDK path")
            .trim()
            .to_string();
        assert!(!path.is_empty(), "empty macOS SDK path from xcrun");
        path
    })
}

/// C23 テスト用の `Command` を生成する。
///
/// macOS では Homebrew LLVM の既定設定ファイル（`etc/clang/*.cfg`）による `-isysroot` 固定を上書きし、
/// `DEVELOPER_DIR` に従う SDK を使うため `xcrun --sdk macosx --show-sdk-path` を `-isysroot` で明示する。
pub fn c23_command() -> (OsString, Command) {
    let cc = c_compiler();
    let mut cmd = Command::new(&cc);
    cmd.arg("-std=c23")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror");
    #[cfg(target_os = "macos")]
    {
        cmd.arg("-isysroot").arg(macos_sdk_path());
    }
    (cc, cmd)
}
