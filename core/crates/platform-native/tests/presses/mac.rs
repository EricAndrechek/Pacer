use std::ffi::c_void;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};
use std::{env, fs, mem, ptr};

use pacer_platform_native::hear_presses_during;

const IN_APP: &str = "Acme.app/Contents/MacOS/presses";
const INFO: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
    <plist version=\"1.0\"><dict>\
    <key>CFBundleIdentifier</key><string>com.example.acme.presses</string>\
    <key>CFBundleExecutable</key><string>presses</string>\
    <key>CFBundlePackageType</key><string>APPL</string>\
    </dict></plist>\n";

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

pub fn is_in_app() -> bool {
    env::current_exe().unwrap().ends_with(IN_APP)
}

pub fn start_in_an_app() {
    let folder = env::temp_dir().join(format!("pacer-presses-{}", std::process::id()));
    let program = folder.join(IN_APP);
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::copy(env::current_exe().unwrap(), &program).unwrap();
    fs::write(folder.join("Acme.app/Contents/Info.plist"), INFO).unwrap();
    let ended = Command::new(&program).status().unwrap();
    fs::remove_dir_all(&folder).unwrap();
    assert!(ended.success(), "in an app: {ended}");
}

static TOLD: OnceLock<Sender<ThreadId>> = OnceLock::new();

/// As the system tells of a press.
extern "C" fn tell(_: *mut c_void) {
    let _ = TOLD.get().unwrap().send(thread::current().id());
}

pub fn in_an_app() {
    let main = thread::current().id();
    let (tells, told) = channel();
    TOLD.set(tells).unwrap();
    let heard_by = hear_presses_during("work", move || {
        // SAFETY: the queue is always there, and `tell` takes nothing.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, ptr::null_mut(), tell) };
        told.recv_timeout(Duration::from_secs(20))
    });
    assert_eq!(heard_by.unwrap(), Ok(main));

    // Again, with work that may be over before anything is served.
    for number in 0..100 {
        assert_eq!(hear_presses_during("work", || number).unwrap(), number);
    }

    // What goes wrong in the work goes wrong here.
    std::panic::set_hook(Box::new(|_| {}));
    let wrong = std::panic::catch_unwind(|| hear_presses_during("work", || panic!("as asked")));
    drop(std::panic::take_hook());
    assert!(wrong.is_err());

    let before = processor_time();
    let begun = Instant::now();
    hear_presses_during("work", || thread::sleep(Duration::from_secs(2))).unwrap();
    let took = processor_time() - before;
    assert!(begun.elapsed() >= Duration::from_secs(2));
    // A main thread that only looks again and again would need all of that time.
    assert!(took < Duration::from_millis(100), "{took:?}");
}

fn processor_time() -> Duration {
    // SAFETY: all zeros is a value of it, which the call then fills in.
    let used = unsafe {
        let mut used: libc::rusage = mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &raw mut used);
        used
    };
    [used.ru_utime, used.ru_stime]
        .iter()
        .map(|it| Duration::new(it.tv_sec as u64, it.tv_usec as u32 * 1000))
        .sum()
}
