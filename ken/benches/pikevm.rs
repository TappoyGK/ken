//! Suz・Rin 想定ユースケースに沿った外部依存なしの PikeVM ベンチマーク。
//!
//! 実行方法: `cargo bench --locked -p ken`

use std::alloc::{Layout, alloc, dealloc};
use std::hint::black_box;
use std::time::{Duration, Instant};

use ken::{
    Allocator, Budget, Capture, CompileLimits, Cursor, ProgramRef, Workspace, captures,
    compile_into, find, full_match, is_match,
};

struct StdAlloc;

unsafe impl Allocator for StdAlloc {
    fn alloc(&mut self, size: usize, align: usize) -> *mut u8 {
        if size == 0 {
            return std::ptr::null_mut();
        }
        let layout = Layout::from_size_align(size, align).expect("valid layout");
        unsafe { alloc(layout) }
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8, size: usize, align: usize) {
        if size == 0 || ptr.is_null() {
            return;
        }
        let layout = Layout::from_size_align(size, align).expect("valid layout");
        unsafe { dealloc(ptr, layout) }
    }
}

fn alloc_ws_buf(prog: ProgramRef<'_>, with_captures: bool) -> Vec<u8> {
    let size = Workspace::required_bytes(prog, with_captures).expect("ws size");
    let align = Workspace::required_align();
    let mut buf = vec![0u8; size + align];
    let offset = (align - (buf.as_ptr() as usize % align)) % align;
    buf.split_off(offset)
}

fn make_large_text(size_bytes: usize, tail: &str) -> String {
    assert!(size_bytes >= tail.len());
    let body_len = size_bytes - tail.len();
    let mut text = String::with_capacity(size_bytes);
    let chunk = "alpha_beta gamma_delta epsilon zeta eta theta iota kappa lambda ";
    while text.len() < body_len {
        text.push_str(chunk);
    }
    text.truncate(body_len);
    text.push_str(tail);
    assert_eq!(text.len(), size_bytes);
    text
}

fn bench_median<F: FnMut() -> u64>(
    name: &str,
    bytes_per_iter: usize,
    samples: usize,
    mut f: F,
) -> u64 {
    // ウォームアップと基準予算消費量の記録
    let expected_budget = f();
    assert!(expected_budget > 0, "{name}: budget must be consumed");

    let mut durations = Vec::with_capacity(samples);
    for _ in 0..samples {
        let start = Instant::now();
        let spent = f();
        durations.push(start.elapsed());
        assert_eq!(
            spent, expected_budget,
            "{name}: budget consumption must be deterministic"
        );
    }
    durations.sort_unstable();
    let median: Duration = durations[samples / 2];
    let secs = median.as_secs_f64();
    let mb_per_sec = if bytes_per_iter > 0 && secs > 0.0 {
        (bytes_per_iter as f64 / (1024.0 * 1024.0)) / secs
    } else {
        0.0
    };
    println!(
        "{name:<32} median={:8.3} ms  ({:7.2} MiB/s)  budget={expected_budget}",
        secs * 1_000.0,
        mb_per_sec
    );
    expected_budget
}

fn main() {
    let mut out_alloc = StdAlloc;
    let mut scratch_alloc = StdAlloc;
    let limits = CompileLimits::default();
    let samples = 5usize;

    // 1〜8 MiB の大容量入力に対する is_match / find / 文字クラス / captures
    for &mb in &[1usize, 8usize] {
        let size = mb << 20;
        let text_miss = make_large_text(size, "");
        let text_tail_kv = make_large_text(size, " target_key=12345");

        // 1a. 日付パターン不一致全走査（is_match / find の予算一致も検証）
        {
            let mut cb = Budget::new(1_000_000);
            let compiled = compile_into(
                "[0-9]{4}-[0-9]{2}-[0-9]{2}",
                limits,
                &mut cb,
                &mut out_alloc,
                &mut scratch_alloc,
            )
            .expect("compile date");
            let prog = compiled.as_ref();
            let mut ws_buf = alloc_ws_buf(prog, false);
            let ws = Workspace::from_buf(prog, false, &mut ws_buf).expect("ws");

            let b_is = bench_median(
                &format!("large_{mb}mb_is_match_miss"),
                text_miss.len(),
                samples,
                || {
                    let mut b = Budget::new(u64::MAX);
                    let m = is_match(prog, ws, black_box(&text_miss), &mut b).expect("is_match");
                    assert!(!m);
                    u64::MAX - b.remaining
                },
            );
            let b_find = bench_median(
                &format!("large_{mb}mb_find_miss"),
                text_miss.len(),
                samples,
                || {
                    let mut b = Budget::new(u64::MAX);
                    let sp = find(prog, ws, black_box(&text_miss), &mut b).expect("find");
                    assert!(sp.is_none());
                    u64::MAX - b.remaining
                },
            );
            assert_eq!(
                b_is, b_find,
                "large_{mb}mb is_match and find must consume identical budget"
            );
            unsafe { compiled.destroy(&mut out_alloc) };
        }

        // 1b. 小レンジ文字クラス（レンジ 4 個）
        {
            let mut cb = Budget::new(1_000_000);
            let compiled = compile_into(
                "[a-zA-Z0-9_]+@example\\.com",
                limits,
                &mut cb,
                &mut out_alloc,
                &mut scratch_alloc,
            )
            .expect("compile small class");
            let prog = compiled.as_ref();
            let mut ws_buf = alloc_ws_buf(prog, false);
            let ws = Workspace::from_buf(prog, false, &mut ws_buf).expect("ws");

            bench_median(
                &format!("large_{mb}mb_class_small_is_match"),
                text_miss.len(),
                samples,
                || {
                    let mut b = Budget::new(u64::MAX);
                    let m = is_match(prog, ws, black_box(&text_miss), &mut b).expect("is_match");
                    assert!(!m);
                    u64::MAX - b.remaining
                },
            );
            unsafe { compiled.destroy(&mut out_alloc) };
        }

        // 1c. 多レンジ文字クラス（レンジ 12 個）
        {
            let mut cb = Budget::new(1_000_000);
            let compiled = compile_into(
                "[0-13-46-7A-CE-GI-KM-OQ-SU-Wac-eg-ik-m]+!",
                limits,
                &mut cb,
                &mut out_alloc,
                &mut scratch_alloc,
            )
            .expect("compile many class");
            let prog = compiled.as_ref();
            let mut ws_buf = alloc_ws_buf(prog, false);
            let ws = Workspace::from_buf(prog, false, &mut ws_buf).expect("ws");

            bench_median(
                &format!("large_{mb}mb_class_many_is_match"),
                text_miss.len(),
                samples,
                || {
                    let mut b = Budget::new(u64::MAX);
                    let m = is_match(prog, ws, black_box(&text_miss), &mut b).expect("is_match");
                    assert!(!m);
                    u64::MAX - b.remaining
                },
            );
            unsafe { compiled.destroy(&mut out_alloc) };
        }

        // 1d. 大容量入力に対するキャプチャ検索（末尾のみ一致）
        {
            let mut cb = Budget::new(1_000_000);
            let compiled = compile_into(
                "(?<key>[a-z_]+)=(?<val>[0-9]+)",
                limits,
                &mut cb,
                &mut out_alloc,
                &mut scratch_alloc,
            )
            .expect("compile large captures");
            let prog = compiled.as_ref();
            let mut ws_buf = alloc_ws_buf(prog, true);
            let ws = Workspace::from_buf(prog, true, &mut ws_buf).expect("ws cap");
            let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];

            bench_median(
                &format!("large_{mb}mb_captures_tail"),
                text_tail_kv.len(),
                samples,
                || {
                    let mut b = Budget::new(u64::MAX);
                    let m = captures(prog, ws, black_box(&text_tail_kv), &mut b, &mut caps)
                        .expect("captures");
                    assert!(m);
                    assert!(caps[1].participated && caps[2].participated);
                    assert_eq!(
                        &text_tail_kv[caps[1].span.begin..caps[1].span.end],
                        "target_key"
                    );
                    assert_eq!(&text_tail_kv[caps[2].span.begin..caps[2].span.end], "12345");
                    u64::MAX - b.remaining
                },
            );
            unsafe { compiled.destroy(&mut out_alloc) };
        }
    }

    // 2. 病的パターン (a*)*b（線形時間・ε閉包ホットパス）
    {
        let mut cb = Budget::new(1_000_000);
        let compiled = compile_into(
            "(a*)*b",
            limits,
            &mut cb,
            &mut out_alloc,
            &mut scratch_alloc,
        )
        .expect("compile pathological");
        let prog = compiled.as_ref();
        let mut ws_buf = alloc_ws_buf(prog, false);
        let ws = Workspace::from_buf(prog, false, &mut ws_buf).expect("ws");
        let input = "a".repeat(20_000);

        bench_median("pathological_20k_is_match", input.len(), samples, || {
            let mut b = Budget::new(u64::MAX);
            let m = is_match(prog, ws, black_box(&input), &mut b).expect("is_match");
            assert!(!m);
            u64::MAX - b.remaining
        });
        unsafe { compiled.destroy(&mut out_alloc) };
    }

    // 3. 短文字列への大量反復（full_match / find / named captures）
    {
        let mut cb = Budget::new(1_000_000);
        let compiled = compile_into(
            "^(?<key>[a-z_]+)[ \t]*=[ \t]*(?<value>[0-9]+)$",
            limits,
            &mut cb,
            &mut out_alloc,
            &mut scratch_alloc,
        )
        .expect("compile kv");
        let prog = compiled.as_ref();
        let mut ws_nocap_buf = alloc_ws_buf(prog, false);
        let ws_nocap = Workspace::from_buf(prog, false, &mut ws_nocap_buf).expect("ws nocap");
        let mut ws_cap_buf = alloc_ws_buf(prog, true);
        let ws_cap = Workspace::from_buf(prog, true, &mut ws_cap_buf).expect("ws cap");

        let line = "audio_master_volume = 75";
        let iters = 20_000usize;
        let total_bytes = line.len() * iters;

        bench_median("short_20k_full_match", total_bytes, samples, || {
            let mut b = Budget::new(u64::MAX);
            for _ in 0..iters {
                let m = full_match(prog, ws_nocap, black_box(line), &mut b).expect("full_match");
                assert!(m);
            }
            u64::MAX - b.remaining
        });
        bench_median("short_20k_find", total_bytes, samples, || {
            let mut b = Budget::new(u64::MAX);
            for _ in 0..iters {
                let sp = find(prog, ws_nocap, black_box(line), &mut b).expect("find");
                assert!(sp.is_some());
            }
            u64::MAX - b.remaining
        });
        let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];
        bench_median("short_20k_named_captures", total_bytes, samples, || {
            let mut b = Budget::new(u64::MAX);
            for _ in 0..iters {
                let m =
                    captures(prog, ws_cap, black_box(line), &mut b, &mut caps).expect("captures");
                assert!(m);
            }
            u64::MAX - b.remaining
        });
        unsafe { compiled.destroy(&mut out_alloc) };
    }

    // 4. 非重複反復検索（Cursor::next）
    {
        let mut cb = Budget::new(1_000_000);
        let compiled = compile_into(
            "[a-z]+=[0-9]+",
            limits,
            &mut cb,
            &mut out_alloc,
            &mut scratch_alloc,
        )
        .expect("compile cursor");
        let prog = compiled.as_ref();
        let mut ws_buf = alloc_ws_buf(prog, false);
        let ws = Workspace::from_buf(prog, false, &mut ws_buf).expect("ws");
        let mut tokens = String::with_capacity(64 * 1024);
        for i in 0..4000 {
            tokens.push_str("key=");
            tokens.push_str(&i.to_string());
            tokens.push(' ');
        }
        let mut caps = [Capture::none(); 1];

        bench_median("cursor_4k_tokens", tokens.len(), samples, || {
            let mut b = Budget::new(u64::MAX);
            let mut cur = Cursor::new(prog, black_box(&tokens));
            let mut count = 0usize;
            while cur.next(ws, &mut b, &mut caps).expect("cursor next") {
                count += 1;
            }
            assert_eq!(count, 4000);
            u64::MAX - b.remaining
        });
        unsafe { compiled.destroy(&mut out_alloc) };
    }
}
