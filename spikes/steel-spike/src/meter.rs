//! What a memory budget takes: Steel has none, so the host counts.
//!
//! [`CountingAlloc`] wraps the system allocator and keeps the number
//! of live bytes; a binary opts in with `#[global_allocator]` (ae
//! would, in its `main`). [`MemoryWatchdog`] polls that number while a
//! package runs and raises the package's interrupt flag when the heap
//! has grown past the budget since the call began.
//!
//! The count is process-wide, not per package: ae runs packages on one
//! thread, one call at a time, so growth during a call is the call's,
//! give or take what other threads allocate meanwhile.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use steel::steel_vm::ThreadStateController;

static LIVE: AtomicIsize = AtomicIsize::new(0);

/// The system allocator, counting live bytes.
pub struct CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            LIVE.fetch_add(
                new_size as isize - layout.size() as isize,
                Ordering::Relaxed,
            );
        }
        new
    }
}

/// Live heap bytes, if the binary installed [`CountingAlloc`]
/// (otherwise always 0).
pub fn live_bytes() -> isize {
    LIVE.load(Ordering::Relaxed)
}

/// Interrupts a package when the heap grows more than `limit` bytes
/// past where it was when the watchdog was armed.
pub struct MemoryWatchdog {
    stop: Arc<AtomicBool>,
    handle: thread::JoinHandle<MemoryReport>,
}

/// What the memory watchdog saw.
#[derive(Debug, Clone, Copy)]
pub struct MemoryReport {
    /// When the budget was crossed and the flag raised, if it was.
    pub fired_at: Option<Instant>,
    /// The most the heap grew past the baseline, sampled every poll.
    pub peak_growth: isize,
}

impl MemoryWatchdog {
    pub fn arm(controller: ThreadStateController, limit: usize, poll: Duration) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let baseline = live_bytes();
        let stop_flag = stop.clone();
        let handle = thread::spawn(move || {
            let mut report = MemoryReport {
                fired_at: None,
                peak_growth: 0,
            };
            while !stop_flag.load(Ordering::Relaxed) {
                let growth = live_bytes() - baseline;
                report.peak_growth = report.peak_growth.max(growth);
                if report.fired_at.is_none() && growth > limit as isize {
                    report.fired_at = Some(Instant::now());
                    controller.interrupt();
                }
                thread::sleep(poll);
            }
            report
        });
        MemoryWatchdog { stop, handle }
    }

    pub fn disarm(self) -> MemoryReport {
        self.stop.store(true, Ordering::Relaxed);
        self.handle.join().expect("memory watchdog thread")
    }
}
