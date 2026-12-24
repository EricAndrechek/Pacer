//! What the allocator keeps of the memory that was freed.

/// Gives the system back the pages that the allocator keeps after they were freed, as it does
/// after a burst of long answers: on a Mac they would count in the footprint, and glibc keeps
/// them in an arena for each thread that ran at the same time. Takes a millisecond or so, and
/// the next allocations that need the pages again take them back. Where there is nothing to do
/// it does nothing: musl gives them back by itself.
pub fn give_back() {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: no zone is every zone, and a goal of 0 is as much as there is. It takes the
        // allocator's own locks and touches only memory that nobody has.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: it takes a number, and the allocator's own locks.
        unsafe { libc::malloc_trim(0) };
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// libmalloc's, in every process. What it gave back, in bytes.
    fn malloc_zone_pressure_relief(
        zone: *mut libc::malloc_zone_t,
        goal: libc::size_t,
    ) -> libc::size_t;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What it gives back cannot be read without asking the system for more than this; it must
    /// leave what is in use as it was.
    #[test]
    fn what_is_in_use_stays() {
        let kept: Vec<Vec<u8>> = (0..64).map(|n| vec![n; 64 * 1024]).collect();
        let freed: Vec<Vec<u8>> = (0..64).map(|n| vec![n; 64 * 1024]).collect();
        drop(freed);
        give_back();
        give_back();
        for (n, kept) in (0u8..).zip(&kept) {
            assert!(kept.iter().all(|byte| *byte == n));
        }
    }
}
