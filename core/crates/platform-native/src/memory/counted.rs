//! What a thread allocates, counted, for the tests that hold Pacer to it (`core/docs/cost.md`).
//!
//! A count is the same on any computer under any load, as a time or what the system says of a
//! process's memory never is. A test program that has [`Counted`] as its allocator counts what
//! each of its threads asks of the allocator; [`during`] says it of one piece of work. What C
//! code allocates, SQLite's own memory among it, is not counted: this is about what Pacer's
//! own code asks for.
//!
//! Only with the feature `testing`, which programs that people get are built without.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// The system's allocator, which counts what each thread asks of it:
/// `#[global_allocator] static COUNTED: Counted = Counted;` in a test program.
pub struct Counted;

thread_local! {
    // Plain numbers that are there from the start and need no cleaning up: reading one inside
    // the allocator allocates nothing.
    static CALLS: Cell<u64> = const { Cell::new(0) };
    static BYTES: Cell<u64> = const { Cell::new(0) };
    static HELD: Cell<i64> = const { Cell::new(0) };
    static MOST: Cell<i64> = const { Cell::new(0) };
    static LARGEST: Cell<u64> = const { Cell::new(0) };
}

/// What a piece of work asked of the allocator, on the thread it ran on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Allocated {
    /// How often it asked for memory, or for a block to be made larger or smaller.
    pub calls: u64,
    /// The bytes it asked for, all together.
    pub bytes: u64,
    /// The most it held at one moment, over what the thread held when the work began.
    pub most: u64,
    /// The largest block it asked for. Of one over 2 MB macOS keeps the pages for a while after
    /// it was freed, and does not use them for the next.
    pub largest: u64,
}

fn took(size: usize, instead_of: usize) {
    let _ = LARGEST.try_with(|largest| largest.set(largest.get().max(size as u64)));
    let (size, instead_of) = (size as i64, instead_of as i64);
    let _ = CALLS.try_with(|calls| calls.set(calls.get() + 1));
    let _ = BYTES.try_with(|bytes| bytes.set(bytes.get() + size.cast_unsigned()));
    let held = HELD.try_with(|held| {
        held.set(held.get() + size - instead_of);
        held.get()
    });
    if let Ok(held) = held {
        let _ = MOST.try_with(|most| most.set(most.get().max(held)));
    }
}

fn gave(size: usize) {
    let _ = HELD.try_with(|held| held.set(held.get() - size as i64));
}

// SAFETY: every block comes from the system's allocator and goes back to it, with the layout
// it was asked for; the counting beside it touches numbers of this thread only.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        took(layout.size(), 0);
        // SAFETY: the caller's layout, as the caller must give it.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        took(layout.size(), 0);
        // SAFETY: as above.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        took(size, layout.size());
        // SAFETY: the caller's block, with the layout it was allocated with.
        unsafe { System.realloc(block, layout, size) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        gave(layout.size());
        // SAFETY: as above.
        unsafe { System.dealloc(block, layout) }
    }
}

/// What `work` asked of the allocator on this thread. All zero in a program whose allocator
/// is not [`Counted`]: [`is_counting`] tells.
pub fn during<T>(work: impl FnOnce() -> T) -> (T, Allocated) {
    let (calls, bytes, held) = (CALLS.get(), BYTES.get(), HELD.get());
    MOST.set(held);
    LARGEST.set(0);
    let done = work();
    let allocated = Allocated {
        calls: CALLS.get() - calls,
        bytes: BYTES.get() - bytes,
        most: (MOST.get() - held).max(0).cast_unsigned(),
        largest: LARGEST.get(),
    };
    (done, allocated)
}

/// Whether this program's allocator counts: a test that budgets allocations says so first, or
/// a program without it would pass with nothing counted.
pub fn is_counting() -> bool {
    during(|| drop(std::hint::black_box(Box::new(0_u64))))
        .1
        .calls
        > 0
}
