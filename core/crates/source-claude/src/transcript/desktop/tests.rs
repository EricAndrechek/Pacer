use super::super::testing::Folder;
use super::*;

const PERSON: &str = "44444444-4444-4444-8444-444444444444";
const ACME: &str = "22222222-2222-4222-8222-222222222222";
const GLOBEX: &str = "33333333-3333-4333-8333-333333333333";

fn places(apps: &Folder) -> Places {
    Places {
        apps: Some(apps.path().to_owned()),
        ..Places::default()
    }
}

fn desktop(apps: &Folder) -> Desktop {
    Desktop::find(&places(apps))
}

fn account(id: &str) -> AccountId {
    AccountId::in_realm("anthropic", id)
}

#[test]
fn it_is_found_by_the_sessions_that_it_keeps() {
    let apps = Folder::new();
    apps.folder("Claude/Cache");
    apps.folder("Other/claude-code-sessions");
    assert_eq!(places(&apps).sessions_of_desktop(), None);
    assert_eq!(Places::default().sessions_of_desktop(), None);

    let one = apps.folder("Claude/local-agent-mode-sessions");
    apps.folder("Claude-work/claude-code-sessions");
    #[cfg(unix)]
    apps.link("Claude", "Claude again");
    assert_eq!(desktop(&apps).installs.len(), 2);
    assert_eq!(desktop(&apps).agents(), [one]);
    assert_eq!(places(&apps).sessions_of_desktop(), Some(0));
}

/// On any system, by any name, and each once however it is named.
#[test]
fn a_folder_that_somebody_named_is_one_too() {
    let apps = Folder::new();
    let one = apps.folder("Claude/local-agent-mode-sessions");
    let elsewhere = Folder::new();
    let other = elsewhere.folder("acme/local-agent-mode-sessions");
    elsewhere.folder("empty");
    let named = ["acme", "acme/", "empty", "gone"].map(|it| elsewhere.path().join(it));
    let mut places = Places {
        desktops: named.to_vec(),
        ..Places::default()
    };
    assert_eq!(
        Desktop::find(&places).agents(),
        std::slice::from_ref(&other)
    );
    assert_eq!(
        named.map(|it| has_sessions(&it)),
        [true, true, false, false]
    );

    places.apps = Some(apps.path().to_owned());
    places.desktops.push(apps.path().join("Claude"));
    let mut both = vec![one, other];
    both.sort();
    assert_eq!(Desktop::find(&places).agents(), both);
}

#[test]
fn each_session_of_an_agent_is_a_root_of_the_account_that_it_is_kept_by() {
    let apps = Folder::new();
    let agents = format!("Claude/local-agent-mode-sessions/{PERSON}");
    let projects = |of: &str| apps.folder(&format!("{agents}/{of}/.claude/projects"));
    let mut expected = vec![
        (projects(&format!("{ACME}/local_1")), account(ACME)),
        (projects(&format!("{ACME}/agent/local_2")), account(ACME)),
        (projects(&format!("{GLOBEX}/local_3")), account(GLOBEX)),
    ];
    // Not sessions: what is not by an id, has another name, or has no transcripts yet.
    projects("not-an-id/local_4");
    projects(&format!("{ACME}/other"));
    apps.folder(&format!("{agents}/{ACME}/local_5/.claude"));
    apps.file(&format!("{agents}/{ACME}/local_1.json"), "{}");
    apps.folder(&format!(
        "Claude/local-agent-mode-sessions/skills-plugin/{ACME}/local_6/.claude/projects"
    ));
    // Nor one whose transcripts are everybody's.
    #[cfg(unix)]
    {
        let one = format!("{agents}/{ACME}/local_7/.claude");
        apps.folder("claude/projects");
        apps.folder(&one);
        apps.link("claude/projects", &format!("{one}/projects"));
    }

    let (roots, unread) = desktop(&apps).roots();
    let roots = roots.into_iter().map(|root| {
        assert!(!root.is_project);
        (root.folder, root.account.unwrap())
    });
    let mut roots: Vec<_> = roots.collect();
    roots.sort();
    expected.sort();
    assert_eq!((roots, unread), (expected, 0));
}

#[test]
fn a_record_says_whose_a_session_is() {
    let apps = Folder::new();
    let code = format!("Claude/claude-code-sessions/anything/{ACME}");
    let of = |session: &str| format!(r#"{{"sessionId":"local_1","cliSessionId":"{session}"}}"#);
    apps.file(&format!("{code}/local_1.json"), of("s1"));
    // Written over many lines, with the field far down.
    let other = "x".repeat(20_000);
    let late =
        format!("{{\n  \"mcp\": [\"{other}\"],\n  \"cliSessionId\": \"s2\",\n  \"a\": 1\n}}\n");
    apps.file(&format!("{code}/local_2.json"), late);
    // Not there yet, cut off before it and after it, of another kind.
    apps.file(&format!("{code}/local_3.json"), r#"{"cliSessionId":null}"#);
    apps.file(&format!("{code}/local_4.json"), r#"{"sessionId":"loc"#);
    apps.file(
        &format!("{code}/local_5.json"),
        of("s5").trim_end_matches('}'),
    );
    apps.file(&format!("{code}/other.json"), of("s6"));
    apps.file(&format!("{code}/local_7.json"), "");
    // What somebody named so in what they wrote is no field of the record.
    let quoted = r#"{"title":"\"cliSessionId\":\"s8\"","in":{"cliSessionId":"s8"}}"#;
    apps.file(&format!("{code}/local_8.json"), quoted);
    // An agent has one too.
    let agent = format!("Claude/local-agent-mode-sessions/{PERSON}/{GLOBEX}/agent");
    apps.file(&format!("{agent}/local_9.json"), of("s9"));

    let found = desktop(&apps).recorded();
    let expected = [("s1", ACME), ("s2", ACME), ("s5", ACME), ("s9", GLOBEX)];
    let expected = expected.map(|(session, of)| (session.to_owned(), Some(account(of))));
    assert_eq!(found, expected.into());
}

#[test]
fn a_session_that_two_accounts_have_is_nobodys() {
    let apps = Folder::new();
    let record = |install: &str, of: &str, session: &str| {
        let text = format!(r#"{{"cliSessionId":"{session}"}}"#);
        let name = format!("{install}/claude-code-sessions/p/{of}/local_{session}.json");
        apps.file(&name, text);
    };
    record("Claude", ACME, "s1");
    record("Claude-work", GLOBEX, "s1");
    record("Claude", ACME, "s2");
    record("Claude-work", ACME, "s2");
    let records = Records::of(desktop(&apps));
    assert_eq!(records.account("s1"), None);
    assert_eq!(records.account("s2"), Some(&account(ACME)));
    assert_eq!(records.account("s3"), None);
}

/// A record that is never read past the field: what comes after it is an error.
#[test]
fn nothing_is_read_behind_the_session() {
    struct End;
    impl io::Read for End {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("read on"))
        }
    }
    let record = br#"{"a":[1,{"b":2}],"cliSessionId":"s1","#.as_slice();
    let mut session = None;
    let _ = read_session(io::Read::chain(record, End), &mut session);
    assert_eq!(session.as_deref(), Some("s1"));
}
