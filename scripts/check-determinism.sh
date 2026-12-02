#!/bin/sh
# Debug と Release で仕様例集の全結果を書き出し、バイト単位で比較する。
set -eu
cd "$(dirname "$0")/.."
snapshot_dir=$(mktemp -d)
trap 'rm -rf "$snapshot_dir"' EXIT HUP INT TERM
KEN_DETERMINISM_OUTPUT="$snapshot_dir/debug.txt" \
    cargo test --locked -p ken --test spec_cases determinism::write_snapshot -- --exact --ignored
KEN_DETERMINISM_OUTPUT="$snapshot_dir/release.txt" \
    cargo test --locked --release -p ken --test spec_cases determinism::write_snapshot -- --exact --ignored
cmp "$snapshot_dir/debug.txt" "$snapshot_dir/release.txt"
printf 'Determinism: Debug/Release snapshots match (%s lines).\n' "$(wc -l < "$snapshot_dir/debug.txt" | tr -d ' ')"
# CI ではプラットフォーム間でも同じスナップショットか照合する。
if [ -n "${GITHUB_OUTPUT:-}" ]; then
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$snapshot_dir/debug.txt" | awk '{print "digest=" $1}' >> "$GITHUB_OUTPUT"
    else
        sha256sum "$snapshot_dir/debug.txt" | awk '{print "digest=" $1}' >> "$GITHUB_OUTPUT"
    fi
fi
