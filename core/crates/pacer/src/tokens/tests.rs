use serde_json::json;

use super::*;

const TOKEN: &str = "sk-ant-oat01-MARKER-typed-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn parse(words: &[&str]) -> Result<(Task, bool), Failure> {
    read(words.iter().map(OsString::from).collect())
}

#[test]
fn a_token_on_the_command_line_is_refused_and_not_repeated() {
    assert_eq!(parse(&[]).unwrap(), (Task::List, false));
    assert_eq!(parse(&["--json"]).unwrap(), (Task::List, true));
    assert_eq!(parse(&["add"]).unwrap(), (Task::Add, false));
    let remove = parse(&["remove", "3F2A9c"]).unwrap();
    assert_eq!(remove, (Task::Remove("3f2a9c".to_owned()), false));
    let option = format!("--token={TOKEN}");
    for words in [
        &["add", TOKEN][..],
        &["add", "--json", TOKEN],
        &["remove", TOKEN],
        &[TOKEN],
        &["add", &option],
        &["remove", "3f2a9c1b04de0"],
    ] {
        let failure = parse(words).unwrap_err();
        assert_eq!(failure.code, 1, "{words:?}");
        assert!(
            !failure.message().contains("MARKER"),
            "{}",
            failure.message()
        );
    }
    let failure = parse(&["add", TOKEN]).unwrap_err();
    assert!(failure.message().contains("from the input"));
    assert!(HELP.lines().all(|line| line.chars().count() <= 80));
}

#[test]
fn each_token_is_told_by_its_fingerprint_and_what_came_of_it() {
    let now = Moment::read("2026-12-18T13:00:00Z").unwrap().0;
    let answer = json!({
        "schemaVersion": 1,
        "canAdd": true,
        "tokens": [{
            "fingerprint": "3f2a9c1b04de",
            "account": "acme",
            "plan": "Max 20x",
            "source": "keychain",
            "isKept": true,
            "isRemovable": false,
            "lastAnswer": "too-often",
            "lastAskedAt": "2026-12-18T12:58:00Z",
            "nextAskAt": "2026-12-18T13:03:00Z"
        }, {
            "fingerprint": "77aa00bb11cc",
            "source": "added",
            "isKept": true,
            "isRemovable": true
        }]
    });
    assert_eq!(
        list(&answer, now),
        "  3f2a9c1b04de  keychain, Max 20x, account acme, kept\n      too often 2 min ago; \
         asked with next in 3 min\n  \
         77aa00bb11cc  added, account not known yet, kept\n      not asked with again\n"
    );
    let none = json!({ "tokens": [], "canAdd": false });
    assert!(list(&none, now).starts_with("The daemon asks with no token now."));
}
