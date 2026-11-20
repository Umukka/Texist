//! Requested heap bytes on the benchmark thread during a profiling scope.
#![cfg_attr(not(feature = "bench-memory"), allow(dead_code))]
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};

struct Allocator;

#[cfg_attr(feature = "bench-memory", global_allocator)]
static ALLOCATOR: Allocator = Allocator;

#[derive(Clone, Copy, Default)]
struct Stats {
    live: usize,
    peak: usize,
    allocated: usize,
    calls: usize,
}

thread_local! {
    static STATS: Cell<Option<Stats>> = const { Cell::new(None) };
}

fn record(allocated: Option<usize>, freed: usize) {
    let _ = STATS.try_with(|state| {
        if let Some(mut stats) = state.get() {
            let bytes = allocated.unwrap_or(0);
            stats.live = stats.live + bytes - freed;
            stats.peak = stats.peak.max(stats.live);
            stats.allocated += bytes;
            stats.calls += usize::from(allocated.is_some());
            state.set(Some(stats));
        }
    });
}

// SAFETY: All allocation operations forward the original arguments to System.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            record(Some(layout.size()), 0);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            record(Some(layout.size()), 0);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record(None, layout.size());
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, size) };
        if !new.is_null() {
            record(Some(size), layout.size());
        }
        new
    }
}

pub fn profile<T>(case: &str, backend: &str, setup: impl FnOnce() -> T, run: impl FnOnce(&mut T)) {
    assert!(
        cfg!(feature = "bench-memory"),
        "--profile-memory requires --features bench-memory"
    );
    // Only setup-owned state may be freed or resized during the measured operation.
    STATS.set(Some(Stats::default()));
    let mut state = setup();
    let setup = STATS.get().unwrap();
    STATS.set(Some(Stats {
        live: setup.live,
        peak: setup.live,
        ..Stats::default()
    }));
    run(&mut state);
    let operation = STATS.replace(None).unwrap();

    for (phase, stats) in [("setup", setup), ("operation", operation)] {
        println!(
            "MEMORY {case} {backend} {phase} live_bytes={} peak_bytes={} allocated_bytes={} allocation_calls={}",
            stats.live, stats.peak, stats.allocated, stats.calls
        );
    }
}
