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

fn bench_median<F: FnMut()>(name: &str, bytes_per_iter: usize, samples: usize, mut f: F) {
    // ウォームアップ
    f();

    let mut durations = Vec::with_capacity(samples);
    for _ in 0..samples {
        let start = Instant::now();
        f();
        durations.push(start.elapsed());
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
        "{name:<32} median={:8.3} ms  ({:7.2} MiB/s)",
        secs * 1_000.0,
        mb_per_sec
    );
}

fn main() {
    let mut out_alloc = StdAlloc;
    let mut scratch_alloc = StdAlloc;
    let limits = CompileLimits::default();
    let samples = 5usize;

    // 1 MiB ASCII テキスト（数字列を含まないため末尾まで走査する）
    let mut text_1mb = String::with_capacity(1024 * 1024);
    let chunk = "alpha_beta gamma_delta epsilon zeta eta theta iota kappa lambda ";
    while text_1mb.len() < 1024 * 1024 {
        text_1mb.push_str(chunk);
    }
    text_1mb.truncate(1024 * 1024);

    // 1. 1 MiB 入力での is_match / find（日付パターン不一致全走査）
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

        bench_median("large_1mb_is_match_miss", text_1mb.len(), samples, || {
            let mut b = Budget::new(u64::MAX);
            let m = is_match(prog, ws, black_box(&text_1mb), &mut b).expect("is_match");
            assert!(!m);
        });
        bench_median("large_1mb_find_miss", text_1mb.len(), samples, || {
            let mut b = Budget::new(u64::MAX);
            let sp = find(prog, ws, black_box(&text_1mb), &mut b).expect("find");
            assert!(sp.is_none());
        });
        unsafe { compiled.destroy(&mut out_alloc) };
    }

    // 2. 1 MiB 入力での小レンジ文字クラス（レンジ 4 個）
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
            "large_1mb_class_small_is_match",
            text_1mb.len(),
            samples,
            || {
                let mut b = Budget::new(u64::MAX);
                let m = is_match(prog, ws, black_box(&text_1mb), &mut b).expect("is_match");
                assert!(!m);
            },
        );
        unsafe { compiled.destroy(&mut out_alloc) };
    }

    // 3. 1 MiB 入力での多レンジ文字クラス（レンジ 12 個）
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
            "large_1mb_class_many_is_match",
            text_1mb.len(),
            samples,
            || {
                let mut b = Budget::new(u64::MAX);
                let m = is_match(prog, ws, black_box(&text_1mb), &mut b).expect("is_match");
                assert!(!m);
            },
        );
        unsafe { compiled.destroy(&mut out_alloc) };
    }

    // 4. 病的パターン (a*)*b（線形時間・ε閉包ホットパス）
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
        });
        unsafe { compiled.destroy(&mut out_alloc) };
    }

    // 5. 短文字列への大量反復（find / full_match / named captures）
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
        });
        bench_median("short_20k_find", total_bytes, samples, || {
            let mut b = Budget::new(u64::MAX);
            for _ in 0..iters {
                let sp = find(prog, ws_nocap, black_box(line), &mut b).expect("find");
                assert!(sp.is_some());
            }
        });
        let mut caps = vec![Capture::none(); usize::from(prog.capture_count)];
        bench_median("short_20k_named_captures", total_bytes, samples, || {
            let mut b = Budget::new(u64::MAX);
            for _ in 0..iters {
                let m =
                    captures(prog, ws_cap, black_box(line), &mut b, &mut caps).expect("captures");
                assert!(m);
            }
        });
        unsafe { compiled.destroy(&mut out_alloc) };
    }

    // 6. 非重複反復検索（Cursor::next）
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
        });
        unsafe { compiled.destroy(&mut out_alloc) };
    }
}
