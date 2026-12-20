//! How an import went, or goes, written down for whoever asks the daemon (`/v1/store`): an app
//! that has it done shows how far it is, also when it was closed meanwhile.

use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use pacer_api::{Import, LeftOut, Moment};
use pacer_domain::UtcMs;
use pacer_platform_native::{SystemClock, files};
use pacer_ports::Clock;
use serde::{Deserialize, Serialize};

use crate::import::Ended;
use crate::open::{VERSION, build, locations};
use crate::{Failure, import, progress};

const FILE: &str = "import.json";
/// Held for as long as one runs, so that one which was killed is not taken for one that does.
const LOCK: &str = "import.lock";

const LOOKS: usize = 10;

/// What [`import::run`] ends with when something of the old store is not here.
const DOES_NOT_HOLD: u8 = 3;

/// Every field but the first two is absent when there is nothing to say of it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Written {
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    build: Option<u64>,
    began: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    doing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    share: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended: Option<i64>,
    whole: bool,
    settings: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    trouble: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    left: Vec<LeftOut>,
}

impl Written {
    fn read(data: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(data.join(FILE)).ok()?).ok()
    }

    /// Nobody depends on it: the import goes on where it cannot be written.
    fn write(&self, data: &Path) {
        let text = serde_json::to_vec(self).unwrap_or_default();
        let _ = files::put_if_new(&data.join(FILE), &text, 0o600);
    }
}

/// `pacer import`, with what it does and how it ends written down.
pub fn run(words: Vec<OsString>) -> Result<u8, Failure> {
    let Some((data, lock)) = begin(&words) else {
        return import::run(words).map(|ended| ended.code);
    };
    let UtcMs(began) = SystemClock.now();
    let written = Written {
        version: VERSION.to_owned(),
        build: build(),
        began,
        doing: Some("Looking at what is there…".to_owned()),
        share: Some(0.0),
        ..Written::default()
    };
    written.write(&data);
    let shared = Arc::new(Mutex::new(written));
    let (hearing, place) = (Arc::clone(&shared), data.clone());
    progress::also_tell(Box::new(move |what, share| {
        let mut written = hearing.lock().unwrap_or_else(PoisonError::into_inner);
        written.doing = Some(what.to_owned());
        // What does not know how far it is lies between two that do. And it only grows.
        if let Some(share) = share {
            let whole_percent = (share * 100.0).floor() / 100.0;
            written.share = Some(whole_percent.max(written.share.unwrap_or(0.0)));
        }
        written.write(&place);
    }));

    let ended = import::run(words);
    let mut written = shared.lock().unwrap_or_else(PoisonError::into_inner);
    (written.doing, written.share) = (None, None);
    written.ended = Some(SystemClock.now().0);
    written.whole = ended.as_ref().is_ok_and(|ended| ended.code == 0);
    written.trouble = match &ended {
        Ok(Ended { code: 0, .. }) => None,
        Ok(Ended {
            code: DOES_NOT_HOLD,
            trouble,
            ..
        }) => Some(trouble.clone().unwrap_or_else(|| {
            "Something is missing, or is not as it was. `pacer import mac-store` says what."
                .to_owned()
        })),
        Ok(_) => Some("It ended early.".to_owned()),
        Err(failure) => Some(failure.message.clone()),
    };
    let ended = ended.map(|ended| {
        (written.settings, written.left) = (true, named(ended.left));
        ended.code
    });
    written.write(&data);
    drop(lock);
    ended
}

/// As the API has them, each once.
fn named(left: pacer_import_mac::LeftOut) -> Vec<LeftOut> {
    let all = left.into_iter().flat_map(|(why, names)| {
        names.into_iter().map(move |name| LeftOut {
            kind: import::word(why).to_owned(),
            name,
        })
    });
    let mut all: Vec<_> = all.collect();
    all.dedup();
    all
}

/// `None` for a question about the command, where there is no folder to write in, and beside
/// another one, which tells of itself.
fn begin(words: &[OsString]) -> Option<(PathBuf, File)> {
    let is_question = words.iter().any(|word| word == "--help" || word == "-h");
    if is_question || words.first()? != "mac-store" {
        return None;
    }
    let data = locations().ok()?.data;
    // Nothing is made here: whether there is anything to import is not known yet.
    let mut options = File::options();
    let lock = options.create(true).append(true).open(data.join(LOCK));
    let lock = lock.ok()?;
    // A daemon that looks whether one runs has it for no time at all.
    for _ in 0..LOOKS {
        if lock.try_lock().is_ok() {
            return Some((data, lock));
        }
        SystemClock.sleep(Duration::from_millis(20));
    }
    None
}

/// The last one, or the one that runs.
pub fn last(data: &Path) -> Option<Import> {
    let written = Written::read(data)?;
    let runs = File::open(data.join(LOCK)).is_ok_and(|lock| lock.try_lock_shared().is_err());
    Some(Import {
        version: written.version,
        build: written.build,
        began_at: Moment(UtcMs(written.began)),
        doing: written.doing.filter(|_| runs),
        share: written.share.filter(|_| runs),
        ended_at: written.ended.map(|at| Moment(UtcMs(at))),
        is_whole: written.whole,
        has_settings: written.settings,
        trouble: written.trouble,
        left: written.left,
    })
}
