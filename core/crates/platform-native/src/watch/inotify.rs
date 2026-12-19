//! Linux: inotify. Each folder is watched for itself, so new ones have to be noticed
//! and added, and the system allows only so many.

use std::collections::{BTreeSet, HashMap};
use std::ffi::{CString, OsStr, c_int};
use std::fs;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;

use pacer_ports::{OnChange, PlatformError, WatchGuard};

use super::{OTHER_COMPUTERS, failed};

/// After a change, how long to wait before asking for more: whoever writes a line
/// often writes the next one soon. What is written meanwhile is not heard of, and a command
/// may be asking for it, so this has to be shorter than a program takes to start.
const JOINED_MS: c_int = 1;

const MASK: u32 = libc::IN_CREATE
    | libc::IN_MODIFY
    | libc::IN_MOVED_TO
    | libc::IN_MOVED_FROM
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_ONLYDIR;

const TOO_MANY: PlatformError =
    PlatformError::Unavailable("fs.inotify.max_user_watches allows too few folders");

/// Drives whose changes may be made where this system does not see them: shared ones,
/// the Windows drives in WSL2 (9p), and a folder of the computer around a container
/// (FUSE, which some sync programs use too).
const SILENT: [i64; 6] = [
    0x6969,      // NFS
    0x517b,      // SMB
    0xfe53_4d42, // SMB2
    0xff53_4d42, // CIFS
    0x0102_1997, // 9p
    0x6573_5546, // FUSE
];

pub fn watch(roots: &[PathBuf], changed: OnChange) -> Result<WatchGuard, PlatformError> {
    let mut folders = Folders::new(roots)?;
    for root in roots {
        if is_silent(root)? {
            return Err(OTHER_COMPUTERS);
        }
        folders.add(root)?;
    }
    let (stopping, stop) = pipe()?;
    let thread = thread::Builder::new().name("watch".to_owned());
    let thread = thread
        .spawn(move || {
            if let Err(error) = folders.follow(&stopping, &changed) {
                changed(Err(error));
            }
        })
        .map_err(|error| PlatformError::Failed {
            what: "starting to watch folders",
            code: error.raw_os_error(),
        })?;
    Ok(WatchGuard::new(move || {
        drop(stop); // the other end sees that and returns
        let _ = thread.join();
    }))
}

struct Folders {
    roots: Vec<PathBuf>,
    inotify: fs::File,
    by_watch: HashMap<c_int, PathBuf>,
}

impl Folders {
    fn new(roots: &[PathBuf]) -> Result<Self, PlatformError> {
        // SAFETY: makes a descriptor, which the file then owns.
        let inotify = unsafe {
            let inotify = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
            if inotify < 0 {
                return Err(match io::Error::last_os_error().raw_os_error() {
                    Some(libc::EMFILE) => PlatformError::Unavailable(
                        "fs.inotify.max_user_instances allows no more programs to watch",
                    ),
                    _ => failed("starting to watch folders"),
                });
            }
            fs::File::from_raw_fd(inotify)
        };
        Ok(Self {
            roots: roots.to_vec(),
            inotify,
            by_watch: HashMap::new(),
        })
    }

    /// Watches `folder` and all in it. One that is gone by now is no error.
    fn add(&mut self, folder: &Path) -> Result<(), PlatformError> {
        let mut left = vec![folder.to_path_buf()];
        while let Some(folder) = left.pop() {
            let Ok(name) = CString::new(folder.as_os_str().as_bytes()) else {
                continue;
            };
            // SAFETY: a descriptor and a C string that live through the call.
            let watch =
                unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), name.as_ptr(), MASK) };
            if watch < 0 {
                match io::Error::last_os_error().raw_os_error() {
                    Some(libc::ENOSPC | libc::ENOMEM) => return Err(TOO_MANY),
                    Some(libc::ENOENT | libc::ENOTDIR | libc::EACCES) => continue,
                    _ => return Err(failed("watching a folder")),
                }
            }
            // After the watch, so that a folder made meanwhile is either listed or told.
            let inside = fs::read_dir(&folder).into_iter().flatten().flatten();
            let folders = inside.filter(|it| it.file_type().is_ok_and(|kind| kind.is_dir()));
            left.extend(folders.map(|it| it.path()));
            self.by_watch.insert(watch, folder);
        }
        Ok(())
    }

    fn follow(mut self, stopping: &OwnedFd, changed: &OnChange) -> Result<(), PlatformError> {
        let mut events = vec![0; 64 * 1024];
        loop {
            if wait(&[stopping.as_raw_fd(), self.inotify.as_raw_fd()], -1)? {
                return Ok(());
            }
            let mut paths = BTreeSet::new();
            loop {
                let read = match self.inotify.read(&mut events) {
                    Ok(read) => read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => return Err(failed("hearing of changes")),
                };
                let mut rest = &events[..read];
                while let Some((event, after)) = Event::first_of(rest) {
                    self.take(&event, &mut paths)?;
                    rest = after;
                }
            }
            if !paths.is_empty() {
                let paths: Vec<_> = paths.into_iter().collect();
                changed(Ok(&paths));
            }
            if wait(&[stopping.as_raw_fd()], JOINED_MS)? {
                return Ok(());
            }
        }
    }

    fn take(&mut self, event: &Event, paths: &mut BTreeSet<PathBuf>) -> Result<(), PlatformError> {
        let is = |kind: u32| event.mask & kind != 0;
        if is(libc::IN_Q_OVERFLOW) {
            // Whatever was lost, it was in one of these.
            paths.extend(self.roots.iter().cloned());
            return Ok(());
        }
        let Some(folder) = self.by_watch.get(&event.watch) else {
            return Ok(());
        };
        if is(libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED | libc::IN_UNMOUNT) {
            if self.roots.contains(folder) {
                return Err(PlatformError::Unavailable("the folder is gone"));
            }
            if is(libc::IN_IGNORED) {
                self.by_watch.remove(&event.watch);
            }
            return Ok(()); // the folder it was in tells of it
        }
        let path = folder.join(event.name);
        if is(libc::IN_ISDIR) {
            if is(libc::IN_MOVED_FROM) {
                self.forget(&path);
            }
            if is(libc::IN_CREATE | libc::IN_MOVED_TO) {
                // Told as a whole: files in it may be older than the watch on it.
                self.add(&path)?;
            }
        }
        paths.insert(path);
        Ok(())
    }

    /// A folder that was moved is still watched, under a name that is wrong now.
    fn forget(&mut self, gone: &Path) {
        let inotify = self.inotify.as_raw_fd();
        self.by_watch.retain(|watch, folder| {
            let keep = !folder.starts_with(gone);
            if !keep {
                // SAFETY: two numbers. A watch that has ended by itself is an error
                // that changes nothing.
                unsafe { libc::inotify_rm_watch(inotify, *watch) };
            }
            keep
        });
    }
}

/// One `struct inotify_event`: four numbers, then the name, filled up with zeros.
struct Event<'a> {
    watch: c_int,
    mask: u32,
    name: &'a OsStr,
}

impl<'a> Event<'a> {
    fn first_of(bytes: &'a [u8]) -> Option<(Self, &'a [u8])> {
        let (watch, rest) = bytes.split_first_chunk::<4>()?;
        let (mask, rest) = rest.split_first_chunk::<4>()?;
        let (_, rest) = rest.split_first_chunk::<4>()?; // pairs the two halves of a move
        let (length, rest) = rest.split_first_chunk::<4>()?;
        let (name, rest) = rest.split_at_checked(u32::from_ne_bytes(*length) as usize)?;
        let end = name.iter().position(|byte| *byte == 0);
        let event = Self {
            watch: c_int::from_ne_bytes(*watch),
            mask: u32::from_ne_bytes(*mask),
            name: OsStr::from_bytes(&name[..end.unwrap_or(name.len())]),
        };
        Some((event, rest))
    }
}

/// Waits until one of them can be read, and says whether it is the first. After `most`
/// milliseconds that is no; -1 waits for good.
fn wait(files: &[c_int], most: c_int) -> Result<bool, PlatformError> {
    let mut files: Vec<_> = files
        .iter()
        .map(|fd| libc::pollfd {
            fd: *fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    loop {
        // SAFETY: a list of that length which lives through the call.
        let ready = unsafe { libc::poll(files.as_mut_ptr(), files.len() as libc::nfds_t, most) };
        if ready >= 0 {
            return Ok(files.first().is_some_and(|file| file.revents != 0));
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(failed("waiting for changes"));
        }
    }
}

fn pipe() -> Result<(OwnedFd, OwnedFd), PlatformError> {
    let (from, to) = io::pipe().map_err(|error| PlatformError::Failed {
        what: "starting to watch folders",
        code: error.raw_os_error(),
    })?;
    Ok((from.into(), to.into()))
}

fn is_silent(root: &Path) -> Result<bool, PlatformError> {
    let root = CString::new(root.as_os_str().as_bytes());
    let root = root.map_err(|_| PlatformError::Unavailable("the folder's name"))?;
    let mut drive = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: both pointers live through the call, and the second is read only when it
    // says that it filled it in.
    let drive = unsafe {
        if libc::statfs(root.as_ptr(), drive.as_mut_ptr()) != 0 {
            return Err(failed("looking at a folder to watch"));
        }
        drive.assume_init()
    };
    // Which integer it is differs from system to system; the numbers are 32 bits.
    #[allow(clippy::cast_possible_truncation, clippy::unnecessary_cast)]
    let kind = drive.f_type as u32;
    Ok(SILENT.contains(&i64::from(kind)))
}
