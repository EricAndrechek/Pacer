//! The texts that a message can have in it. None of these types takes a text as it comes:
//! it is one of a list of our own, or it has a form that only the thing it stands for has.
//! So whoever builds a message cannot put somebody's words into it by mistake, and neither
//! can a file that was changed by hand.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// What any word is that is not in a list.
const OTHER: &str = "other";

macro_rules! words {
    ($(#[$about:meta])* $name:ident: $($word:literal)+) => {
        $(#[$about])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        pub struct $name(&'static str);

        impl $name {
            /// `other` for any word that is not in the list.
            pub fn of(word: &str) -> Self {
                const ALL: &[&str] = &[$($word),+];
                Self(ALL.iter().find(|known| **known == word).unwrap_or(&OTHER))
            }

            pub fn word(self) -> &'static str {
                self.0
            }

            pub fn is_other(self) -> bool {
                self.0 == OTHER
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                String::deserialize(from).map(|word| Self::of(&word))
            }
        }
    };
}

words!(
    /// What was typed after `pacer`.
    Command: "accounts" "config" "daemon" "doctor" "feedback" "gate" "import" "json"
        "licenses" "mode" "online" "projects" "report" "safecap" "sessions" "setup" "status" "telemetry" "update"
        "usage" "wait"
);
words!(
    /// What a gate said.
    Verdict: "go" "paused" "unknown"
);
words!(
    /// A part of the program that works by itself.
    Thread: "main" "door" "errands" "guest" "intake" "intake door" "renew" "reports" "signals"
        "watch"
);
words!(
    /// What a distribution calls itself in `/etc/os-release`. Anybody can write anything
    /// there, so only those that many people have are told apart.
    Distribution: "almalinux" "alpine" "amzn" "arch" "archarm" "bazzite" "bluefin" "cachyos"
        "centos" "chimera" "debian" "deepin" "devuan" "elementary" "endeavouros" "fedora"
        "garuda" "gentoo" "kali" "linuxmint" "macos" "manjaro" "mariner" "azurelinux" "neon"
        "nixos" "nobara" "ol" "opensuse-leap" "opensuse-tumbleweed" "pop" "raspbian" "rhel"
        "rocky" "sled" "sles" "solus" "ubuntu" "void" "wolfi" "zorin"
);
words!(Processor: "arm64" "x86_64");
words!(
    /// The C library of the system. Pacer brings its own.
    Libc: "glibc" "mac" "musl"
);
words!(
    /// `linux` is one of which nothing says whether the machine is a real one.
    Kind: "container" "linux" "mac" "metal" "vm" "wsl"
);
words!(
    /// How Pacer got here. `app`: as a part of the Mac app.
    Installed: "app" "by-hand" "homebrew" "package" "script"
);
words!(
    /// What Anthropic calls what people pay for.
    Plan: "Enterprise" "Free" "Max" "Pro" "Team" "Ultra"
);
words!(
    /// Who told of a limit, by the names that the crate for Claude Code gives them.
    Source: "claude-swap" "plugin" "plugin-usage" "statusline" "telemetry" "usage-endpoint"
);
words!(
    /// What becomes of a pause that somebody waits out.
    PauseEnd: "accepted" "fell" "reset" "switched" "too-far" "unconfirmed" "unread"
);
words!(
    /// Something whose time is taken.
    Timed: "catch-up" "first-look" "gate" "status" "usage"
);
words!(
    /// What the language itself says went wrong.
    Wrong: "a divisor of zero" "a list ended before its index" "a number too large"
        "a range outside its list" "a text cut inside a letter" "an error nobody expected"
        "nothing where something was expected" "two used one thing at the same time"
        "a thread could not be started" "what cannot be reached was reached"
);

impl Wrong {
    /// From the words of the standard library, whose beginning is always the same. What
    /// comes after it can be anything, and so can a message of anybody else's.
    pub fn read(message: &str) -> Self {
        const SAYS: [(&str, &str); 16] = [
            ("index out of bounds", "a list ended before its index"),
            ("range start index", "a range outside its list"),
            ("range end index", "a range outside its list"),
            ("slice index starts at", "a range outside its list"),
            ("byte index", "a text cut inside a letter"),
            ("start byte index", "a text cut inside a letter"),
            ("end byte index", "a text cut inside a letter"),
            (
                "called `Option::unwrap()` on a `None`",
                "nothing where something was expected",
            ),
            (
                "called `Result::unwrap()` on an `Err`",
                "an error nobody expected",
            ),
            ("attempt to divide by zero", "a divisor of zero"),
            (
                "attempt to calculate the remainder with",
                "a divisor of zero",
            ),
            ("attempt to ", "a number too large"),
            ("already borrowed", "two used one thing at the same time"),
            (
                "already mutably borrowed",
                "two used one thing at the same time",
            ),
            ("failed to spawn thread", "a thread could not be started"),
            (
                "internal error: entered unreachable code",
                "what cannot be reached was reached",
            ),
        ];
        let known = SAYS.iter().find(|(start, _)| message.starts_with(start));
        Self::of(known.map_or(OTHER, |(_, says)| says))
    }
}

/// It does not look like what it is said to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotThat;

impl fmt::Display for NotThat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a text that may be sent")
    }
}

macro_rules! checked {
    ($(#[$about:meta])* $name:ident: $is_one:expr) => {
        $(#[$about])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            pub fn read(text: &str) -> Option<Self> {
                let is_one: fn(&str) -> bool = $is_one;
                is_one(text).then(|| Self(text.to_owned()))
            }

            pub fn text(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = NotThat;

            fn try_from(text: String) -> Result<Self, NotThat> {
                Self::read(&text).ok_or(NotThat)
            }
        }
    };
}

checked!(
    /// `0.1.0`, `1.2.0-beta.1`
    Version: |text| {
        let (numbers, more) = text.split_once('-').unwrap_or((text, "1"));
        let is_number = |part: &str| {
            (1..=4).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
        };
        let is_more = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.';
        (1..=3).contains(&numbers.split('.').count())
            && numbers.split('.').all(is_number)
            && (1..=12).contains(&more.len())
            && more.bytes().all(is_more)
    }
);
checked!(
    /// The name of a field, as programmers write them: `cache_read_input_tokens`, with what
    /// Pacer puts in front, as in `missing cost-state modelUsage`. An id, a token, a path and
    /// what a person writes look different.
    Field: |text| {
        let is_word = |word: &str| {
            word.len() <= 40
                && word.starts_with(|first: char| first.is_ascii_lowercase())
                && word.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        };
        text.len() <= 80
            && text.split([' ', '.', '-']).count() <= 5
            && text.split([' ', '.', '-']).all(is_word)
            && text.bytes().filter(u8::is_ascii_digit).count() <= 3
    }
);
checked!(
    /// One of Anthropic's models by its versioned id: `claude-`, lowercase words, then a
    /// version number (`claude-sonnet-5-6`, `claude-3-5-sonnet`). An alias without one
    /// (`claude-sonnet-acme-prod`) can be a company's own name for a deployment, so it is
    /// never a tag or a fingerprint. The same rule as the Mac app's
    /// `UnpricedModelReport.isVersionedClaudeID`.
    ClaudeModel: |text| {
        let mut parts = text.split('-');
        let is_ours = text.len() <= 60
            && text.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            && parts.next() == Some("claude");
        let mut has_version = false;
        for part in parts {
            match part.bytes().next() {
                None => return false,
                Some(first) if first.is_ascii_digit() => {
                    has_version = true;
                    break;
                }
                Some(_) if part.bytes().all(|byte| byte.is_ascii_lowercase()) => {}
                Some(_) => return false,
            }
        }
        is_ours && has_version
    }
);
checked!(
    /// A file that this program was made from: `crates/daemon/src/follow.rs`.
    File: |text| {
        let is_one = |byte: u8| byte.is_ascii_alphanumeric() || b"_-.+/".contains(&byte);
        text.len() <= 160
            && text.ends_with(".rs")
            && !text.starts_with('/')
            && !text.contains("..")
            && text.bytes().all(is_one)
    }
);
checked!(
    /// A function of ours, as the compiler calls it.
    Function: |text| {
        let is_one =
            |byte: u8| byte.is_ascii_alphanumeric() || b"_:<>{}#,&*()[]'-=; ".contains(&byte);
        let is_ours = text.trim_start_matches('<').starts_with("pacer")
            || (text.starts_with('<') && text.contains(" as pacer"));
        text.len() <= 200 && is_ours && text.bytes().all(is_one)
    }
);
checked!(
    /// What was being done: one of our own error texts, as in `opening the store`. They are
    /// written with letters alone, unlike anything that would name a thing.
    Doing: |text| {
        text.len() <= 60 && text.bytes().all(|byte| byte.is_ascii_alphabetic() || b" ,'".contains(&byte))
    }
);

impl Doing {
    /// `'static`: from our source, where nothing from outside is.
    pub fn of(what: &'static str) -> Option<Self> {
        Self::read(what)
    }
}

impl File {
    /// From where the compiler found it, which can be below the home of whoever built this.
    /// `None` for a file that is neither ours nor of something Pacer is made of.
    pub fn of(found: &str) -> Option<Self> {
        if let Some((_, after)) = found.split_once("/registry/src/") {
            return Self::read(after.split_once('/')?.1);
        }
        if let Some((_, after)) = found.split_once("/library/") {
            return Self::read(&format!("std/{after}"));
        }
        let ours = ["crates/", "xtask/"];
        let is_ours = ours.iter().any(|ours| found.starts_with(ours));
        is_ours.then(|| Self::read(found)).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_that_nobody_listed_is_other() {
        assert_eq!(Plan::of("Ultra").word(), "Ultra");
        assert_eq!(Plan::of("Acme's plan").word(), "other");
        assert!(Distribution::of("acmeos").is_other());
        // From a file too, whoever wrote that.
        let read: Vec<Command> = serde_json::from_str(r#"["gate", "alice@acme.example"]"#).unwrap();
        assert_eq!(read, [Command::of("gate"), Command::of("other")]);
        assert_eq!(serde_json::to_string(&read).unwrap(), r#"["gate","other"]"#);
    }

    #[test]
    fn the_language_says_what_went_wrong_and_not_with_what() {
        for (message, expected) in [
            (
                "index out of bounds: the len is 3 but the index is 7",
                "a list ended before its index",
            ),
            (
                "called `Result::unwrap()` on an `Err` value: \"/home/alice/acme\"",
                "an error nobody expected",
            ),
            ("attempt to subtract with overflow", "a number too large"),
            ("attempt to divide by zero", "a divisor of zero"),
            ("alice@acme.example", "other"),
            ("", "other"),
        ] {
            assert_eq!(Wrong::read(message).word(), expected, "{message}");
        }
    }

    /// The real ones, or a new compiler would make all of them `other`.
    #[test]
    #[allow(clippy::disallowed_methods, unconditional_panic)]
    fn what_this_compiler_says_is_known() {
        type Panics = fn(&[u8], &str);
        let wrongs: [(Panics, &str); 6] = [
            (
                |list, _| _ = std::hint::black_box(list[list.len()]),
                "a list ended before its index",
            ),
            (
                |list, _| _ = std::hint::black_box(&list[list.len() + 1..]),
                "a range outside its list",
            ),
            (
                |_, text| _ = std::hint::black_box(&text[1..]),
                "a text cut inside a letter",
            ),
            (
                |list, _| _ = list.get(9).copied().unwrap(),
                "nothing where something was expected",
            ),
            (
                |_, text| _ = text.parse::<u8>().unwrap(),
                "an error nobody expected",
            ),
            (
                |list, _| _ = std::hint::black_box(1 / (list.len() - 3)),
                "a divisor of zero",
            ),
        ];
        for (wrong, expected) in wrongs {
            let died = std::panic::catch_unwind(|| {
                wrong(std::hint::black_box(&[1, 2, 3]), std::hint::black_box("é"));
            });
            let payload = died.expect_err("it went wrong");
            let message = match payload.downcast_ref::<String>() {
                Some(message) => message.as_str(),
                None => payload.downcast_ref::<&str>().expect("a text"),
            };
            assert_eq!(Wrong::read(message).word(), expected, "{message}");
        }
    }

    #[test]
    fn only_a_versioned_claude_id_is_a_model_that_may_be_named() {
        for fine in [
            "claude-sonnet-5-6",
            "claude-3-5-sonnet",
            "claude-opus-5-6",
            "claude-haiku-4-5",
            // Nothing after the version is looked at, as with the Mac app's rule.
            "claude-sonnet-5-6-acme-prod",
        ] {
            assert!(ClaudeModel::read(fine).is_some(), "{fine}");
        }
        for odd in [
            "",
            "claude",
            "claude-",
            "claude-sonnet",
            "claude-sonnet-acme-prod",
            "claude-sonnet-5-6[1m]",
            "Claude-Sonnet-5-6",
            "<synthetic>",
            "gpt-5",
            "acme/claude-sonnet-5-6",
            "claude-sonnet--5",
            "claude-sonnet-5-6/home/alice",
        ] {
            assert!(ClaudeModel::read(odd).is_none(), "{odd}");
        }
    }

    #[test]
    fn a_field_has_a_name_that_programmers_give() {
        for fine in [
            "missing requestId",
            "missing cost-state modelUsage",
            "limits.some_window-utilization",
            "usage.ephemeral_1h_input_tokens",
            "limits.usage-scopes",
        ] {
            assert!(Field::read(fine).is_some(), "{fine}");
        }
        for odd in [
            "",
            "usage.",
            "usage.(not a plain name)",
            "usage./home/alice",
            "usage.alice@acme.example",
            "usage.Acme",
            "usage.0a1b2c3d",
            "usage.a1b2c3d4e5",
            "one two three four five six",
            "fiducia_\u{e9}",
            "a_name_that_goes_on_for_longer_than_any_that_anybody_gave_a_field",
        ] {
            assert!(Field::read(odd).is_none(), "{odd}");
        }
    }

    #[test]
    fn a_file_is_ours_or_of_what_pacer_is_made_of() {
        for (found, expected) in [
            (
                "crates/daemon/src/follow.rs",
                Some("crates/daemon/src/follow.rs"),
            ),
            (
                "/home/alice/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ureq-3.6.0/src/a.rs",
                Some("ureq-3.6.0/src/a.rs"),
            ),
            (
                "/rustc/0a1b2c/library/core/src/option.rs",
                Some("std/core/src/option.rs"),
            ),
            ("/home/alice/acme/src/main.rs", None),
            ("crates/../../alice.rs", None),
            ("src/main.rs", None),
        ] {
            let file = File::of(found);
            assert_eq!(file.as_ref().map(File::text), expected, "{found}");
        }
    }

    #[test]
    fn a_function_is_one_of_ours() {
        for ours in [
            "pacer::daemon::run",
            "<pacer_engine::Engine>::catch_up",
            "<alloc::vec::Vec<T> as pacer_ports::Clock>::now",
            "pacer_daemon::renew::renew::{{closure}}",
        ] {
            assert!(Function::read(ours).is_some(), "{ours}");
        }
        for not in ["core::panicking::panic", "main", "pacer: /home/alice", ""] {
            assert!(Function::read(not).is_none(), "{not}");
        }
    }

    #[test]
    fn a_version_is_numbers() {
        for fine in ["0.1.0", "13", "24.04", "1.2.0-beta.1"] {
            assert!(Version::read(fine).is_some(), "{fine}");
        }
        for odd in [
            "",
            "1.",
            "v1",
            "1.2.3.4",
            "1.2.3-Alice's",
            "1.2.3-",
            "12345",
        ] {
            assert!(Version::read(odd).is_none(), "{odd}");
        }
        assert!(serde_json::from_str::<Version>("\"alice\"").is_err());
    }
}
