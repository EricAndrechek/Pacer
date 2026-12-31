//! What the system says of this process, and what it gives to one that asks.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, Instant};

/// By chance, from the system.
pub fn random() -> io::Result<[u8; 16]> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// From now on no file is made of what this process has in memory if it crashes, and no
/// other program of the same person can read it there. For one that keeps a login's token
/// for as long as it runs. Elsewhere than on Linux no such file is made by default.
pub fn keep_memory_private() {
    // SAFETY: it changes a setting of this process, and takes no pointer.
    #[cfg(target_os = "linux")]
    unsafe {
        let (off, none): (libc::c_ulong, libc::c_ulong) = (0, 0);
        libc::prctl(libc::PR_SET_DUMPABLE, off, none, none, none);
    }
}

/// Lets this process have up to `most` files open at once, as far as the system lets it
/// without a person, and says how many it may have now. A service that launchd starts on a
/// Mac may have 256 unless it asks, and systemd's 1,024, while the most they may ask for is
/// far more. `None` where nobody says.
pub fn open_files_up_to(most: u64) -> Option<u64> {
    #[cfg(unix)]
    {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is a whole `rlimit`, which the call fills in.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } != 0 {
            return None;
        }
        let want = most.min(limit.rlim_max);
        if limit.rlim_cur < want {
            let raised = libc::rlimit {
                rlim_cur: want,
                rlim_max: limit.rlim_max,
            };
            // SAFETY: it reads a whole `rlimit`. A Mac refuses more than a process may have
            // (`kern.maxfilesperproc`), and the limit stays as it was.
            if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const raised) } == 0 {
                limit.rlim_cur = want;
            }
        }
        Some(limit.rlim_cur)
    }
    #[cfg(not(unix))]
    {
        let _ = most;
        None
    }
}

/// How much memory this process has now and the most it ever had, in megabytes. On a Mac
/// that is the footprint Activity Monitor shows as Memory; on Linux the resident set and
/// its peak. Elsewhere nothing says it.
pub fn memory() -> Option<(u64, u64)> {
    #[cfg(target_os = "macos")]
    {
        footprint()
    }
    #[cfg(not(target_os = "macos"))]
    {
        memory_in(&fs::read_to_string("/proc/self/status").ok()?)
    }
}

#[cfg(target_os = "macos")]
fn footprint() -> Option<(u64, u64)> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: the buffer is a whole `rusage_info_v4`, which is what flavor 4 fills in, and
    // it is only read when the call says that it did.
    let said = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            info.as_mut_ptr().cast::<libc::rusage_info_t>(),
        )
    };
    if said != 0 {
        return None;
    }
    // SAFETY: the call succeeded, so the struct is filled in.
    let info = unsafe { info.assume_init() };
    let megabytes = |bytes: u64| bytes.div_ceil(1024 * 1024);
    Some((
        megabytes(info.ri_phys_footprint),
        megabytes(info.ri_lifetime_max_phys_footprint),
    ))
}

// On a Mac the system says it without a file; the reading stays for its test.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn memory_in(status: &str) -> Option<(u64, u64)> {
    let of = |name: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(name))?;
        let kilobytes: u64 = line.trim().strip_suffix(" kB")?.parse().ok()?;
        Some(kilobytes.div_ceil(1024))
    };
    Some((of("VmRSS:")?, of("VmHWM:")?))
}

/// The C library that the system's own programs use: `glibc`, `musl` or `mac`. Pacer has
/// one of its own and runs with either.
pub fn libc_of_system() -> &'static str {
    if cfg!(target_os = "macos") {
        return "mac";
    }
    let names = fs::read_dir("/lib").into_iter().flatten().flatten();
    let mut names = names.map(|file| file.file_name());
    match names.any(|name| name.to_string_lossy().starts_with("ld-musl-")) {
        true => "musl",
        false => "glibc",
    }
}

/// Whether this computer is a machine made of software. `None` where nothing says it
/// without naming the hardware, as on ARM.
pub fn is_virtual() -> Option<bool> {
    is_virtual_in(&fs::read_to_string(Path::new("/proc/cpuinfo")).ok()?)
}

fn is_virtual_in(about: &str) -> Option<bool> {
    let flags = about.lines().find(|line| line.starts_with("flags"))?;
    Some(flags.split_whitespace().any(|flag| flag == "hypervisor"))
}

/// Has the calling thread make way for what the person works with: on macOS it does what the
/// system calls utility work, elsewhere it is nicer than the rest of the process. As far as
/// the system lets it, and nothing else changes; a thread made later is as it would have been.
pub fn make_way_on_this_thread() {
    #[cfg(target_os = "macos")]
    // SAFETY: it takes no pointer, and changes only the calling thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    // Of the process is of the calling thread on Linux.
    #[cfg(target_os = "linux")]
    // SAFETY: neither takes a pointer, and of 0 they are of the calling thread only.
    unsafe {
        if libc::getpriority(libc::PRIO_PROCESS, 0) < MADE_WAY {
            libc::setpriority(libc::PRIO_PROCESS, 0, MADE_WAY);
        }
    }
}

/// For how long the calling thread has run on a processor so far: not while it waited, for a
/// disk or for its turn. None where the system does not say.
pub fn thread_time() -> Option<Duration> {
    #[cfg(unix)]
    {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: it writes one `timespec`, to the one that is handed to it.
        let is_read = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) };
        let seconds = u64::try_from(time.tv_sec).ok()?;
        let nanos = u32::try_from(time.tv_nsec).ok()?;
        (is_read == 0).then(|| Duration::new(seconds, nanos))
    }
    #[cfg(not(unix))]
    None
}

/// How nice a thread that makes way is: never less than it was.
#[cfg(target_os = "linux")]
const MADE_WAY: libc::c_int = 10;

/// Takes the time, without that for which the computer slept.
#[derive(Debug, Clone, Copy)]
pub struct Stopwatch(Instant);

impl Stopwatch {
    #[allow(clippy::disallowed_methods)] // this is what everyone else uses instead
    pub fn start() -> Self {
        Self(Instant::now())
    }

    pub fn time(&self) -> Duration {
        self.0.elapsed()
    }

    pub fn ms(&self) -> u64 {
        u64::try_from(self.time().as_millis()).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process may ask for no more than the system lets it have: what it gets is as much as
    /// it asked for, or all there is, and it keeps it.
    #[cfg(unix)]
    #[test]
    fn a_process_may_have_more_files_open_where_it_asks() {
        let now = open_files_up_to(0).unwrap();
        assert!(now > 0);
        let more = open_files_up_to(now + 64).unwrap();
        assert!(more >= now, "{more} < {now}");
        assert_eq!(open_files_up_to(0), Some(more), "it gave some back");
    }

    #[test]
    fn chance_is_different_each_time() {
        assert_ne!(random().unwrap(), random().unwrap());
    }

    #[test]
    fn a_thread_that_works_has_run_for_longer() {
        let before = thread_time().unwrap();
        let mut sum = 0_u64;
        while thread_time().unwrap() < before + Duration::from_millis(2) {
            sum = std::hint::black_box(sum.wrapping_add(1));
        }
        assert!(sum > 0);
    }

    /// Pacer goes by both of these, and needs to still.
    #[test]
    fn a_process_with_private_memory_can_still_look_at_itself() {
        keep_memory_private();
        assert!(std::env::current_exe().unwrap().canonicalize().is_ok());
        assert_eq!(
            memory().is_some(),
            cfg!(any(target_os = "linux", target_os = "macos"))
        );
    }

    #[test]
    fn memory_is_read_in_megabytes() {
        let status =
            "Name:\tpacer\nVmPeak:\t  90000 kB\nVmHWM:\t   20481 kB\nVmRSS:\t   10240 kB\n";
        assert_eq!(memory_in(status), Some((10, 21)));
        assert_eq!(memory_in("Name:\tpacer\n"), None);
        assert_eq!(
            memory().is_some(),
            cfg!(any(target_os = "linux", target_os = "macos"))
        );
    }

    #[test]
    fn a_virtual_machine_says_so_on_some_processors() {
        let flags = |more: &str| format!("processor\t: 0\nflags\t\t: fpu sse2 {more}\nbugs\t:\n");
        assert_eq!(is_virtual_in(&flags("hypervisor")), Some(true));
        assert_eq!(is_virtual_in(&flags("avx")), Some(false));
        assert_eq!(is_virtual_in("processor\t: 0\nFeatures\t: fp\n"), None);
    }
}
