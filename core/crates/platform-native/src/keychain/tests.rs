//! With a script in place of `security`, which writes down how it was called. No test here
//! starts the real one, or looks at the real home folder of whoever runs it.

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use super::*;

const SERVICE: &str = "Acme-credentials";
/// As `security` prints an item without being asked for its secret.
const ABOUT: &str = r#"keychain: "/Users/sam/Library/Keychains/login.keychain-db"
version: 512
class: "genp"
attributes:
    0x00000007 <blob>="Acme-credentials"
    0x00000008 <blob>=<NULL>
    "acct"<blob>="sam"
    "cdat"<timedate>=0x32303235303130323033303430355A00  "20250102030405Z\000"
    "crtr"<uint32>=<NULL>
    "mdat"<timedate>=0x32303236313231383132303030315A00  "20261218120001Z\000"
    "svce"<blob>="Acme-credentials"
"#;
const WRITTEN: UtcMs = UtcMs(1_797_595_201_000);

struct Stand {
    folder: PathBuf,
    keychain: LoginKeychain,
}

impl Stand {
    /// `script` can use `$*` and the file `$about`.
    #[allow(clippy::disallowed_methods)]
    fn new(script: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "pacer-keychain-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("about"), ABOUT).unwrap();
        let program = folder.join("security");
        let text = format!(
            "#!/bin/sh\nhere='{}'\nabout=\"$here/about\"\necho \"$*\" >> \"$here/asked\"\n{script}\n",
            folder.display()
        );
        // Written by somebody else: Linux starts nothing that a process has open for writing,
        // and what another test starts just then has everything open that this one has.
        let write = Command::new("/bin/sh")
            .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 700 \"$2\"", "sh"])
            .arg(text)
            .arg(&program)
            .status();
        assert!(write.unwrap().success());
        let keychain = LoginKeychain::stand_in(&program, &folder);
        Self { folder, keychain }
    }

    fn asked(&self) -> Vec<String> {
        let asked = fs::read_to_string(self.folder.join("asked")).unwrap_or_default();
        asked.lines().map(str::to_owned).collect()
    }

    fn read(&self) -> Result<Option<String>, PlatformError> {
        let item = KeychainItem {
            service: SERVICE.to_owned(),
            account: Some("sam".to_owned()),
            written: WRITTEN,
        };
        let secret = self.keychain.read(&item)?;
        Ok(secret.map(|secret| secret.expose().trim_end().to_owned()))
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn an_item_is_found_by_its_owner_and_read_by_the_same_words() {
    let stand = Stand::new("case \"$*\" in *-w) echo '{\"a\":1}';; *) cat \"$about\";; esac");
    let item = stand.keychain.find(SERVICE).unwrap().unwrap();
    assert_eq!(item.account.as_deref(), Some("sam"));
    assert_eq!(item.written, WRITTEN);
    let secret = stand.keychain.read(&item).unwrap().unwrap();
    assert_eq!(secret.expose(), "{\"a\":1}\n");
    let words = format!("find-generic-password -s {SERVICE} -a sam");
    assert_eq!(stand.asked(), [words.clone(), words + " -w"]);
    assert!(stand.keychain.file().ends_with(FILE));
}

#[test]
fn one_without_an_owner_comes_second_and_is_read_without_one() {
    let stand =
        Stand::new("case \"$*\" in *-a*) exit 44;; *-w) echo older;; *) cat \"$about\";; esac");
    let item = stand.keychain.find(SERVICE).unwrap().unwrap();
    assert_eq!(item.account, None);
    let secret = stand.keychain.read(&item).unwrap().unwrap();
    assert_eq!(secret.expose(), "older\n");
    let words = format!("find-generic-password -s {SERVICE}");
    let expected = [format!("{words} -a sam"), words.clone(), words + " -w"];
    assert_eq!(stand.asked(), expected);

    let none = Stand::new("exit 44");
    assert_eq!(none.keychain.find(SERVICE), Ok(None));
    assert_eq!(none.asked().len(), 2);
    assert_eq!(none.read(), Ok(None));
}

#[test]
fn a_no_is_not_asked_about_in_another_way() {
    let locked = PlatformError::Unavailable("the keychain is locked");
    let other = PlatformError::Failed {
        what: ASKING,
        code: Some(5),
    };
    for (code, error) in [
        (36, locked),
        (51, PlatformError::Denied),
        (128, PlatformError::Denied),
        (5, other),
    ] {
        let stand = Stand::new(&format!("echo MARKER; echo MARKER >&2; exit {code}"));
        assert_eq!(stand.keychain.find(SERVICE), Err(error.clone()), "{code}");
        assert_eq!(stand.asked().len(), 1, "{code}");
        assert_eq!(stand.read(), Err(error.clone()), "{code}");
        assert!(!format!("{error} {error:?}").contains("MARKER"));
    }
    let silent = Stand::new("exit 0");
    assert!(silent.read().is_err());
    // It says something else than it did for ten years.
    let odd = Stand::new("echo 'mdat: yesterday'");
    assert!(odd.keychain.find(SERVICE).is_err());
    let gone = LoginKeychain::stand_in(Path::new("/nonexistent/security"), Path::new("/"));
    assert!(gone.find(SERVICE).is_err());
}

#[test]
#[allow(clippy::disallowed_methods)]
fn one_that_waits_for_a_person_is_ended() {
    let mut stand = Stand::new("echo $$ > \"$here/pid\"; exec sleep 60");
    stand.keychain.limit = Duration::from_millis(300);
    let began = Instant::now();
    let waited = PlatformError::Failed {
        what: WAITING,
        code: None,
    };
    assert_eq!(stand.read(), Err(waited));
    assert!(began.elapsed() < Duration::from_secs(20));
    let pid = fs::read_to_string(stand.folder.join("pid")).unwrap();
    let is_there = Command::new("/bin/kill").args(["-0", pid.trim()]).output();
    assert!(!is_there.unwrap().status.success());
    assert!(LIMIT <= Duration::from_secs(5));
}

#[test]
fn what_is_longer_than_a_pipe_holds_comes_whole() {
    let stand = Stand::new(
        "head -c 300000 /dev/zero | tr '\\0' x >&2; head -c 300000 /dev/zero | tr '\\0' y",
    );
    assert_eq!(stand.read().unwrap().unwrap().len(), 300_000);
}

#[test]
fn hexadecimal_digits_are_what_they_stand_for() {
    let hex = |text: &str| -> String { text.bytes().map(|byte| format!("{byte:02x}")).collect() };
    for text in ["{\"name\":\"Žofie\"}", "{\n}"] {
        assert_eq!(plain(hex(text) + "\n"), text);
    }
    for text in ["{\"a\":1}\n", "abc\n", "", "\n", "ff\n"] {
        assert_eq!(plain(text.to_owned()), text);
    }
}

#[test]
fn the_date_is_the_one_of_the_last_change() {
    assert_eq!(written(ABOUT), Some(WRITTEN));
    for text in [
        "",
        "\"mdat\"<timedate>=<NULL>",
        "\"mdat\"<timedate>=0x00  \"2026121812000Z\\000\"",
        "\"mdat\"<timedate>=0x00  \"20261218120000+0100\"",
        "\"mdat\"<timedate>=0x00  \"",
        "\"mdat\"<timedate>=0x00  \"2026121812000é\"",
    ] {
        assert_eq!(written(text), None, "{text}");
    }
}

/// Tests, parity runs and trials have a HOME of their own on a computer whose keychain has
/// somebody's login in it.
#[test]
fn a_keychain_is_for_the_home_folder_of_its_owner_only() {
    let stand = Stand::new("exit 44");
    let made_up = match cfg!(target_os = "macos") {
        true => NoKeychain::OtherHome,
        false => NoKeychain::None,
    };
    assert_eq!(LoginKeychain::of(&stand.folder).err(), Some(made_up));

    let program = stand.keychain.program.clone();
    let other = stand.folder.join("other");
    fs::create_dir_all(&other).unwrap();
    let of = |home: &Path, own: &Path| {
        let account = Some(("sam".to_owned(), own.to_owned()));
        LoginKeychain::if_ours(home, account, &program)
    };
    for (home, own) in [
        (&other, &stand.folder),
        (&stand.folder, &other),
        (&stand.folder, &stand.folder.join("gone")),
    ] {
        assert_eq!(of(home, own).err(), Some(NoKeychain::OtherHome));
    }
    let nobody = LoginKeychain::if_ours(&stand.folder, None, &program);
    assert_eq!(nobody.err(), Some(NoKeychain::OtherHome));
    assert!(stand.asked().is_empty());

    // By another name of the same folder it is the same.
    let link = stand.folder.join("link");
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let ours = of(&link, &other).ok().unwrap();
    assert_eq!(ours.find(SERVICE), Ok(None));
    assert_eq!(stand.asked().len(), 2);
}

#[test]
fn whoever_runs_this_has_a_name_and_a_home() {
    // In a container there can be somebody without an entry.
    if let Some((name, home)) = account() {
        assert!(!name.is_empty() && home.is_absolute());
    }
}
