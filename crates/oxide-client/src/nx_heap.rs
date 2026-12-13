//! Requested live Rust allocation bytes, not RSS or total GPU/process memory.
use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub struct Tracked;
static INNER: horizon_nx::alloc::Allocator = horizon_nx::alloc::Allocator;
static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);

#[inline]
fn add(size: usize) {
    let live = LIVE.fetch_add(size as u64, Relaxed) + size as u64;
    if live > PEAK.load(Relaxed) {
        PEAK.fetch_max(live, Relaxed);
    }
}
#[inline]
fn subtract(size: usize) {
    LIVE.fetch_sub(size as u64, Relaxed);
}

// Keep the existing allocator and its alignment/reallocation behaviour.
// No allocations, locks or logging inside the accounting functions.
unsafe impl GlobalAlloc for Tracked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { INNER.alloc(layout) };
        if !ptr.is_null() { add(layout.size()); }
        ptr
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { INNER.alloc_zeroed(layout) };
        if !ptr.is_null() { add(layout.size()); }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        subtract(layout.size());
        unsafe { INNER.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let result = unsafe { INNER.realloc(ptr, layout, size) };
        // A failed realloc leaves the old allocation alive.
        if !result.is_null() {
            if size >= layout.size() { add(size - layout.size()); }
            else { subtract(layout.size() - size); }
        }
        result
    }
}

pub fn sample() -> (u64, u64) {
    let live = LIVE.load(Relaxed);
    (live, PEAK.load(Relaxed).max(live))
}
