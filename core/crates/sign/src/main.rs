//! Writes the update feed and signs it (`core/docs/update-feed.md`). The release
//! workflow runs it; so can whoever holds the keys.
//!
//! Nothing it writes has not been read back the way a machine will read it, with
//! Pacer's public keys: a feed signed with the wrong key never leaves here.

mod keys;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use pacer_domain::{UtcMs, Zone};
use pacer_update::{Build, FORMAT, Feed, Release, Sha256, TrustedKeys, Version, open};

use keys::PrivateKeys;

const USAGE: &str = "\
pacer-sign add   --version 1.2.3 --urls https://… --build linux-x86_64=FILE … --out FILE
                 [--feed FILE] [--channel stable] [--minimum 1.0.0] [--rollout-hours 48]
pacer-sign pull  --version 1.2.3 --feed FILE --out FILE
pacer-sign renew --feed FILE --out FILE
pacer-sign check --feed FILE [--build linux-x86_64=FILE …]

add    puts a release on top of --feed, the one that is out now (none: the first)
pull   takes a release back
renew  signs the same again, for another --valid-days (90)
check  reads a feed as a machine does, and compares the builds with it. It refuses a
       signature line of a kind that is not written here, which a machine would pass over

The private keys are read from CORE_UPDATE_ED25519_KEY and CORE_UPDATE_MLDSA65_KEY.
--public-keys FOLDER checks with the keys in it instead of Pacer's, for tests.
";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let Some(command) = arguments.next() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let done = Options::read(arguments).and_then(|options| match command.as_str() {
        "add" => sign(&options, add(&options)?),
        "pull" => sign(&options, pull(&options)?),
        "renew" => sign(&options, options.feed()?),
        "check" => check(&options),
        _ => Err("no such command".into()),
    });
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pacer-sign {command}: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `--name value`, each any number of times.
struct Options(BTreeMap<String, Vec<String>>);

impl Options {
    fn read(mut arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        const KNOWN: [&str; 10] = [
            "build",
            "channel",
            "feed",
            "minimum",
            "out",
            "public-keys",
            "rollout-hours",
            "urls",
            "valid-days",
            "version",
        ];
        let mut options = BTreeMap::<_, Vec<_>>::new();
        while let Some(name) = arguments.next() {
            let name = name.strip_prefix("--").filter(|name| KNOWN.contains(name));
            let name = name.ok_or("an option that does not exist")?.to_owned();
            let value = arguments.next().ok_or(format!("--{name} needs a value"))?;
            options.entry(name).or_default().push(value);
        }
        Ok(Self(options))
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name)?.last().map(String::as_str)
    }

    fn need(&self, name: &str) -> Result<&str, String> {
        self.get(name).ok_or(format!("--{name} is missing"))
    }

    fn number(&self, name: &str, otherwise: u32) -> Result<u32, String> {
        self.get(name).map_or(Ok(otherwise), |text| {
            text.parse().map_err(|_| format!("--{name} is a number"))
        })
    }

    /// Which machine a file is for, and the file.
    fn builds(&self) -> Result<Vec<(&str, &Path)>, String> {
        let builds = self.0.get("build").into_iter().flatten();
        builds
            .map(|build| {
                let (target, file) = build.split_once('=').ok_or("--build is TARGET=FILE")?;
                Ok((target, Path::new(file)))
            })
            .collect()
    }

    fn public_keys(&self) -> Result<TrustedKeys, String> {
        let Some(folder) = self.get("public-keys") else {
            return Ok(TrustedKeys::pacer());
        };
        let key = |name| read(&Path::new(folder).join(name));
        let wrong = |_| "a public key has the wrong size";
        Ok(TrustedKeys {
            ed25519: vec![key("ed25519.pub")?.try_into().map_err(wrong)?],
            ml_dsa_65: vec![key("ml-dsa-65.pub")?.try_into().map_err(wrong)?],
        })
    }

    /// The feed that is out now. It is believed no more than a machine would.
    fn feed(&self) -> Result<Feed, String> {
        let file = read(Path::new(self.need("feed")?))?;
        let text = open(&file, &self.public_keys()?).ok_or("that feed is not signed by us")?;
        Feed::read(text).map_err(|error| error.to_string())
    }
}

fn add(options: &Options) -> Result<Feed, String> {
    let now = now()?;
    let mut feed = match options.get("feed") {
        Some(_) => options.feed()?,
        None => Feed {
            format: FORMAT,
            channel: options.get("channel").unwrap_or("stable").into(),
            issued: UtcMs(0),
            expires: UtcMs(0),
            releases: Vec::new(),
        },
    };
    if options.get("channel").is_some_and(|it| it != feed.channel) {
        return Err(format!("that feed is for the channel {}", feed.channel));
    }
    let version = version(options.need("version")?)?;
    if feed
        .releases
        .first()
        .is_some_and(|it| it.version >= version)
    {
        return Err("the feed has this version or a newer one already".into());
    }
    let urls = options.need("urls")?.trim_end_matches('/');
    let mut builds = BTreeMap::new();
    for (target, file) in options.builds()? {
        let name = file.file_name().and_then(|name| name.to_str());
        let program = read(file)?;
        let build = Build {
            url: format!("{urls}/{}", name.ok_or("a build needs a plain file name")?),
            size: program.len() as u64,
            sha256: Sha256::of(&program),
        };
        builds.insert(target.to_owned(), build);
    }
    let release = Release {
        version,
        published: now,
        rollout_hours: options.number("rollout-hours", 0)?,
        minimum: options.get("minimum").map(self::version).transpose()?,
        pulled: false,
        builds,
    };
    feed.releases.insert(0, release);
    Ok(feed)
}

fn pull(options: &Options) -> Result<Feed, String> {
    let mut feed = options.feed()?;
    let version = version(options.need("version")?)?;
    let mut releases = feed.releases.iter_mut();
    let release = releases.find(|release| release.version == version);
    release
        .ok_or("that feed does not have this version")?
        .pulled = true;
    Ok(feed)
}

/// Dates it, signs it, reads it back as a machine does, and only then writes it.
fn sign(options: &Options, mut feed: Feed) -> Result<(), String> {
    let before = feed.issued;
    feed.issued = now()?;
    if feed.issued <= before {
        return Err("that feed was signed later than now; is the clock right?".into());
    }
    let days = i64::from(options.number("valid-days", 90)?);
    feed.expires = UtcMs(feed.issued.0 + days * DAY_MS);
    let problems = feed.problems();
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let text = feed.write().map_err(|error| error.to_string())?;
    let file = PrivateKeys::read(|name| std::env::var(name).ok())?.close(&text);
    let read_back = open(file.as_bytes(), &options.public_keys()?)
        .ok_or("signed, but not with the keys that Pacer trusts; nothing is written")?;
    if Feed::read(read_back).as_ref() != Ok(&feed) {
        return Err("what was written does not read back the same; nothing is written".into());
    }
    let out = PathBuf::from(options.need("out")?);
    fs::write(&out, file).map_err(|error| format!("{}: {error}", out.display()))?;
    describe(&feed);
    Ok(())
}

/// A machine passes over a signature line of a kind it does not know, and so would this.
/// Here it is refused: a program that turned bad could hide something in one, to be
/// carried out with the feed.
fn only_known_lines(file: &[u8]) -> Result<(), String> {
    let end = file.windows(2).position(|two| two == b"\n\n");
    let head = end.and_then(|end| std::str::from_utf8(&file[..end]).ok());
    let mut lines = head.ok_or("that feed has no head of signatures")?.lines();
    if lines.next() != Some("pacer-feed 1") {
        return Err("that feed does not begin as a feed does".into());
    }
    for line in lines {
        let kind = line.split_once(' ').map(|(kind, _)| kind);
        if !matches!(kind, Some("ed25519" | "ml-dsa-65")) {
            return Err("that feed has a line that is not a signature of a kind we write".into());
        }
    }
    Ok(())
}

fn check(options: &Options) -> Result<(), String> {
    only_known_lines(&read(Path::new(options.need("feed")?))?)?;
    let feed = options.feed()?;
    let problems = feed.problems();
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let newest = feed.releases.first().ok_or("it has no releases")?;
    for (target, file) in options.builds()? {
        let program = read(file)?;
        let (size, sha256) = (program.len() as u64, Sha256::of(&program));
        let same = |build: &Build| build.size == size && build.sha256 == sha256;
        if !newest.builds.get(target).is_some_and(same) {
            return Err(format!("{target}: the feed names another file"));
        }
    }
    describe(&feed);
    Ok(())
}

fn describe(feed: &Feed) {
    let day = |at| Zone::utc().day_of(at);
    println!(
        "channel {}, signed {} with both keys, good until {}",
        feed.channel,
        day(feed.issued),
        day(feed.expires)
    );
    for release in &feed.releases {
        let pulled = if release.pulled { ", PULLED" } else { "" };
        let hours = release.rollout_hours;
        println!("{} over {hours} hours{pulled}", release.version);
        for (target, build) in &release.builds {
            println!("  {target}  {} bytes  {}", build.size, build.sha256);
        }
    }
}

fn version(text: &str) -> Result<Version, String> {
    text.parse().map_err(str::to_owned)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

#[allow(clippy::disallowed_methods)] // a release tool, not part of Pacer
fn now() -> Result<UtcMs, String> {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let since = since.map_err(|_| "this machine's clock is wrong")?;
    i64::try_from(since.as_millis())
        .map(UtcMs)
        .map_err(|_| "this machine's clock is wrong".into())
}
