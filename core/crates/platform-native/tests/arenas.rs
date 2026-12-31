//! How many arenas glibc makes once it was told to keep to few. A program of its own: the
//! arenas are the process's, and other tests' threads would have made theirs before.
#![cfg(all(target_os = "linux", target_env = "gnu"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Barrier};
use std::thread;

/// The arenas there are, as the allocator tells of them: a `<heap nr="…">` for each.
fn arenas() -> usize {
    let mut text: *mut libc::c_char = std::ptr::null_mut();
    let mut size: libc::size_t = 0;
    // SAFETY: a stream into memory that glibc allocates and this frees; `malloc_info` writes
    // text to it, and it is read only after the stream was closed, as far as `size` says.
    unsafe {
        let stream = libc::open_memstream(&mut text, &mut size);
        assert!(!stream.is_null());
        assert_eq!(libc::malloc_info(0, stream), 0);
        assert_eq!(libc::fclose(stream), 0);
        let told = std::slice::from_raw_parts(text.cast::<u8>(), size).to_vec();
        libc::free(text.cast());
        String::from_utf8(told)
            .unwrap()
            .matches("<heap nr=")
            .count()
    }
}

/// Sixteen threads that allocate at the same time are given the two arenas there are: left to
/// itself, glibc makes one for each of them.
#[test]
fn threads_that_allocate_together_share_two_arenas() {
    if std::env::var_os("MALLOC_ARENA_MAX").is_some() {
        return;
    }
    pacer_platform_native::memory::keep_in_few_places();
    let together = Arc::new(Barrier::new(16));
    let threads: Vec<_> = (0..16)
        .map(|n: usize| {
            let together = Arc::clone(&together);
            thread::spawn(move || {
                together.wait();
                let kept: Vec<Vec<u8>> =
                    (0..256).map(|size| vec![n as u8; 64 + size * 16]).collect();
                together.wait();
                kept.len()
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 256);
    }
    let arenas = arenas();
    assert!(arenas <= 2, "{arenas} arenas");
}
