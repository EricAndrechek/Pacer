use super::*;
use crate::transcript::testing::Folder;

/// Invented, and looked for in everything that comes out.
pub const TOKEN: &str = "sk-ant-oat01-MARKER-acme";

pub fn login(token: &str, more: &str) -> String {
    format!(
        r#"{{"claudeAiOauth":{{"accessToken":"{token}","refreshToken":"sk-ant-ort01-MARKER",
        "expiresAt":1797600000000,"scopes":["user:inference","user:profile"]{more}}},
        "mcpOAuth":{{"acme":{{"accessToken":"MARKER"}}}}}}"#
    )
}

fn parsed(text: &str) -> Result<Login, NoLogin> {
    parse(text.as_bytes(), UtcMs(7))
}

fn why(text: &str) -> Option<NoLogin> {
    parsed(text).err()
}

#[test]
fn a_login_is_its_token_its_end_and_its_plan() {
    let more = r#","subscriptionType":"max","rateLimitTier":"default_claude_max_20x""#;
    let read = parsed(&login(TOKEN, more)).ok().unwrap();
    assert_eq!(read.token.expose(), TOKEN);
    assert_eq!(read.until, Some(UtcMs(1_797_600_000_000)));
    assert!(read.may_ask);
    assert_eq!(read.plan.name().as_deref(), Some("Ultra"));
    assert_eq!((read.since, read.mark.id.len()), (UtcMs(7), 12));
    assert!(read.mark.id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let other = parsed(&login("sk-ant-oat01-other", "")).ok().unwrap();
    assert_ne!(other.mark.id, read.mark.id);
}

#[test]
fn times_and_scopes_are_read_in_every_form_they_were_seen_in() {
    let with = |end: &str, scopes: &str| {
        let text = format!(
            r#"{{"claudeAiOauth":{{"accessToken":"t","expiresAt":{end},"scopes":{scopes}}}}}"#
        );
        let read = parsed(&text).ok().unwrap();
        (read.until.map(|at| at.0), read.may_ask)
    };
    assert_eq!(with("5", "[]"), (Some(5), true));
    assert_eq!(with("5.9", "null"), (Some(5), true));
    assert_eq!(with("\"5\"", "\"user:profile a\""), (Some(5), true));
    assert_eq!(with("null", "\"a,user:profile\""), (None, true));
    // As `claude setup-token` makes them.
    assert_eq!(with("-3", r#"["user:inference"]"#), (None, false));
    assert_eq!(with("1e300", "[7]"), (None, true));
}

#[test]
fn what_is_no_login_says_why_and_nothing_of_what_is_in_it() {
    let half = &login(TOKEN, "")[..60];
    assert_eq!(why(half), Some(NoLogin::Unreadable));
    assert_eq!(why(""), Some(NoLogin::Unreadable));
    assert_eq!(why("7"), Some(NoLogin::Unreadable));
    assert_eq!(why("{}"), Some(NoLogin::SignedOut));
    let only_servers = r#"{"mcpOAuth":{"acme":{"accessToken":"MARKER"}}}"#;
    assert_eq!(why(only_servers), Some(NoLogin::SignedOut));
    for value in [
        "null",
        "7",
        "[]",
        "\"MARKER\"",
        "{}",
        r#"{"accessToken":""}"#,
    ] {
        let text = format!(r#"{{"claudeAiOauth":{value}}}"#);
        assert_eq!(why(&text), Some(NoLogin::SignedOut), "{value}");
    }
    // It would end the header it is sent in, or begin another.
    for token in ["MARKER\\r\\nhost: evil", "MARKER é", &"x".repeat(5000)] {
        assert_eq!(why(&login(token, "")), Some(NoLogin::Unreadable));
    }
}

#[cfg(unix)]
#[test]
fn every_state_of_the_file_has_its_word() {
    use std::os::unix::fs::PermissionsExt;

    let home = Folder::new();
    let folder = home.folder("claude");
    let state = || of_folder(&folder).err();
    assert_eq!(state(), Some(NoLogin::Missing));
    home.file("claude/.credentials.json.sealed", "{}");
    assert_eq!(state(), Some(NoLogin::Sealed));
    home.file("claude/.credentials.json", "{}");
    assert_eq!(state(), Some(NoLogin::Sealed));
    home.file("claude/.credentials.json", login(TOKEN, ""));
    assert_eq!(state(), None);

    let file = folder.join(FILE);
    fs::set_permissions(&file, Permissions::from_mode(0o000)).unwrap();
    // The superuser reads everything.
    if File::open(&file).is_err() {
        assert_eq!(state(), Some(NoLogin::NotAllowed));
    }
    fs::remove_file(&file).unwrap();
    home.folder("claude/.credentials.json");
    assert_eq!(state(), Some(NoLogin::NoFile));
    fs::remove_dir(&file).unwrap();

    home.file("elsewhere.json", login(TOKEN, ""));
    home.link("elsewhere.json", "claude/.credentials.json");
    assert_eq!(state(), None);
    fs::remove_file(home.path().join("elsewhere.json")).unwrap();
    assert_eq!(state(), Some(NoLogin::Sealed));
    fs::remove_file(&file).unwrap();
    home.file("claude/.credentials.json", " ".repeat(LONGEST as usize + 1));
    assert_eq!(state(), Some(NoLogin::Unreadable));

    use std::fs::Permissions;
}
