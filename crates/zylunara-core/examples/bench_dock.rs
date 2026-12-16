//! Zero-dependency Dock/indicator micro-benchmarks (Phase 9.1).
//! Run: `cargo run --release -p zylunara-core --example bench_dock`
//! No criterion: core stays zero-dependency and offline-buildable.

use std::hint::black_box;
use std::time::Instant;
use zylunara_core::animation::Spring;
use zylunara_core::dock::{dock_window_metrics, magnified_size, DockSlot};
use zylunara_core::launch::{running_flags, RunningRefreshGate, RunningWindow, DEFAULT_TARGETS};

fn bench(name: &str, iters: u32, mut f: impl FnMut()) {
    // Warm-up so pooled paths reach steady-state capacity.
    for _ in 0..1000 {
        f();
    }
    let start = Instant::now();
    for _ in 0..iters {
        f();
    }
    let elapsed = start.elapsed();
    println!(
        "{name:<42} {:>10.1} ns/iter  ({} iters)",
        elapsed.as_nanos() as f64 / f64::from(iters),
        iters
    );
}

fn main() {
    for count in [4usize, 16] {
        let metrics = dock_window_metrics(count, 48.0, 72.0, 8.0, true);
        let mut cursor = 0.0f32;
        bench(&format!("slots_animated count={count}"), 200_000, || {
            cursor = (cursor + 1.7) % metrics.width;
            black_box(metrics.slots_animated(count, Some(cursor), 0.8));
        });
        let mut out: Vec<DockSlot> = Vec::new();
        bench(
            &format!("slots_animated_into count={count}"),
            200_000,
            || {
                cursor = (cursor + 1.7) % metrics.width;
                metrics.slots_animated_into(count, Some(cursor), 0.8, &mut out);
                black_box(&out);
            },
        );
    }
    bench("magnified_size", 1_000_000, || {
        black_box(magnified_size(black_box(37.0), 48.0, 72.0, 140.0));
    });
    let mut spring = Spring::new(0.0, 0.12);
    bench("Spring::step", 1_000_000, || {
        black_box(spring.step(100.0, 1.0 / 120.0));
    });
    let windows: Vec<RunningWindow> = (0..100)
        .map(|i| RunningWindow {
            process_name: format!("app{i}.exe"),
            title: format!("Window {i}"),
        })
        .collect();
    bench("running_flags 100 windows", 20_000, || {
        black_box(running_flags(DEFAULT_TARGETS, &windows));
    });
    let mut gate = RunningRefreshGate::new();
    let mut now = 0u64;
    bench("RunningRefreshGate::on_event", 1_000_000, || {
        now += 16;
        if gate.on_timer(now) {
            // reset happened inside on_timer
        }
        black_box(gate.on_event(now));
    });
}
