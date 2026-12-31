//! What the allocator keeps of the memory that was freed.

#[cfg(feature = "testing")]
pub mod counted;

/// Gives the system back the pages that the allocator keeps after they were freed, as it does
/// after a burst of long answers: on a Mac they would count in the footprint, and glibc keeps
/// them in an arena for each thread that ran at the same time. Takes a millisecond or so, and
/// the next allocations that need the pages again take them back. Where there is nothing to do
/// it does nothing: musl gives them back by itself.
///
/// On a Mac it is for macOS 15 alone. There a program that is not Apple's own has the older
/// allocator, whose answer to this call is to give back the free pages of its small blocks and
/// the large ones it kept (libmalloc 646 and 657, `szone_pressure_relief`; read, not measured:
/// there was no macOS 15 to measure on). The allocator of macOS 26 and 27 answers 0 and gives
/// nothing back, of blocks of any size from 48 bytes to 40 MB, in under a microsecond
/// (measured on 26.6 and 27.0, 2026-12-24): it gives memory back in its own time, within ten
/// seconds on 27, and on 26 only as later allocations come. So the call stays, and costs
/// nothing where it does nothing.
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

/// So many arenas at the most, with glibc.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const ARENAS: libc::c_int = 2;

/// Has the allocator keep what was freed in few places, for a program that stays. glibc
/// makes an arena for every thread that allocates while another does, up to eight for each
/// core, and what was freed in one is kept there for that thread alone: a daemon whose eight
/// readers and four answerers had each had their turn held 155 MB on a 14-core machine where
/// 38 MB were in use, and 78 MB with two arenas. Two, not one: with one, every thread waits
/// for every other.
///
/// To be called before other threads begin: an arena that is there stays. Where
/// `MALLOC_ARENA_MAX` says how many, that holds. With other allocators there is nothing to do.
pub fn keep_in_few_places() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
        // SAFETY: it takes two numbers and sets one of the allocator's own, under its lock.
        unsafe { libc::mallopt(libc::M_ARENA_MAX, ARENAS) };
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
