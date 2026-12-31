use pacer_ports::testing::MemoryVault;

use super::*;
use crate::logins::file::{
    self,
    tests::{TOKEN, login},
};

const NOW: UtcMs = UtcMs(1_797_595_200_000);

#[test]
fn what_is_kept_comes_back_as_it_was_and_what_is_not_a_token_is_left_out() {
    let vault = MemoryVault::default();
    let mut holding = Holding::default();
    assert!(holding.open(&vault, NOW).is_none());
    let text = login(
        TOKEN,
        r#","subscriptionType":"max","rateLimitTier":"default_claude_max_20x""#,
    );
    let found = file::parse(text.as_bytes(), NOW).unwrap();
    assert!(holding.hold(&found, Source::Keychain, None, NOW));
    assert!(!holding.hold(&found, Source::ClaudeCode, None, NOW));
    assert!(holding.save(&vault).is_none());
    assert!(holding.save(&vault).is_none());
    assert_eq!(vault.asked(), ["open", "earlier", "keep"]);
    let written = vault.text().unwrap();
    assert!(
        written.contains(TOKEN) && written.contains("\"source\":\"keychain\""),
        "{written}"
    );

    let mut again = Holding::default();
    assert!(again.open(&vault, NOW).is_none());
    let held = again.get(&found.mark.id).unwrap();
    assert_eq!(held.login.token.expose(), TOKEN);
    assert_eq!(
        (&held.login.mark, held.login.until),
        (&found.mark, found.until)
    );
    assert_eq!(held.login.plan, found.plan);

    // One of a later version's, and one that is no token, among them.
    let more = written.replace(
        "[{",
        r#"[{"token":"a b","source":"added","added":1},{"token":5},{"token":"x","source":"elsewhere","added":1},{"#,
    );
    vault.put(Some(&more));
    let mut again = Holding::default();
    assert!(again.open(&vault, NOW).is_none());
    assert_eq!(again.held.len(), 1);
    // What cannot be read at all is begun anew, and said without a word of it.
    vault.put(Some("{\"tokens\":"));
    let mut again = Holding::default();
    let said = again.open(&vault, NOW).unwrap();
    assert!(
        said.contains("cannot be read") && !said.contains("tokens\":"),
        "{said}"
    );
    assert!(again.held.is_empty());
}

/// As the Mac app wrote them until 0.10, with dates in seconds from 2001.
const POOL: &str = r#"[
  {"credential":{"accessToken":"sk-ant-oat01-MARKER-desk","refreshToken":"sk-ant-ort01-MARKER-renews",
   "expiresAt":830000000.5,"subscriptionType":"max","rateLimitTier":"default_claude_max_20x",
   "storedVersion":2},"source":"desktop"},
  {"credential":{"accessToken":"sk-ant-oat01-MARKER-ended","expiresAt":700000000},"source":"keychain"},
  {"credential":{"accessToken":"not a token"},"source":"parked"},
  {"source":"held"}
]"#;
const HELD: &str =
    r#"{"accessToken":"sk-ant-oat01-MARKER-held","refreshToken":"sk-ant-ort01-MARKER-renews"}"#;

#[test]
fn what_the_mac_app_kept_is_taken_once_and_never_the_token_that_renews() {
    let vault = MemoryVault::default();
    vault.left(&[POOL, HELD, "[{"]);
    let mut holding = Holding::default();
    assert!(holding.open(&vault, NOW).is_none());
    assert_eq!(vault.asked(), ["open", "earlier"]);
    let tokens: Vec<_> = holding
        .held
        .iter()
        .map(|it| it.login.token.expose())
        .collect();
    assert_eq!(
        tokens,
        ["sk-ant-oat01-MARKER-desk", "sk-ant-oat01-MARKER-held"]
    );
    let desk = &holding.held[0];
    assert_eq!(desk.source, Source::Desktop);
    assert_eq!(desk.login.until, Some(UtcMs(1_808_307_200_500)));
    assert_eq!(desk.login.plan.name().as_deref(), Some("Ultra"));
    // It does not say where from: Claude Code's item in the keychain, or Desktop's.
    assert_eq!(holding.held[1].source, Source::Imported);
    // Of an install that nobody knows, so good for each.
    let kept = Kept::default();
    assert!(holding.has_usable_from("any", &kept, NOW));
    assert!(holding.save(&vault).is_none());
    let written = vault.text().unwrap();
    assert!(
        !written.contains("renews") && !written.contains("ended"),
        "{written}"
    );
    // From now on Pacer's own are there, and the Mac app's are not looked at.
    vault.asked();
    let mut again = Holding::default();
    assert!(again.open(&vault, NOW).is_none());
    assert_eq!(vault.asked(), ["open"]);
    assert_eq!(again.held.len(), 2);
}

#[test]
fn what_a_later_version_wrote_is_written_again_as_it_was() {
    let vault = MemoryVault::default();
    let later = format!(
        r#"{{"tokens":[{{"token":"sk-ant-oat01-MARKER-later","source":"codex","added":5,"scope":["x"]}},
            {{"token":"{TOKEN}","source":"added","added":1,"note":"of a later version"}}],
          "removed":["0123456789ab"]}}"#
    );
    vault.put(Some(&later));
    let mut holding = Holding::default();
    assert!(holding.open(&vault, NOW).is_none());
    assert_eq!(holding.held.len(), 1);
    let found = file::parse(login("sk-ant-oat01-MARKER-new", "").as_bytes(), NOW).unwrap();
    assert!(holding.hold(&found, Source::ClaudeCode, None, NOW));
    assert!(holding.save(&vault).is_none());
    let written: Value = serde_json::from_str(&vault.text().unwrap()).unwrap();
    let before: Value = serde_json::from_str(&later).unwrap();
    let entries = written["tokens"].as_array().unwrap();
    assert_eq!(entries.len(), 3, "{written}");
    // The later version's own first, as it was, and what it wrote of one that this knows.
    assert_eq!(entries[0], before["tokens"][0]);
    let known = entries.iter().find(|it| it["token"] == TOKEN).unwrap();
    assert_eq!(known["note"], "of a later version");
    assert_eq!(written["removed"], before["removed"]);
    // Read again by this version: the same.
    let mut again = Holding::default();
    assert!(again.open(&vault, NOW).is_none());
    assert_eq!(again.held.len(), 2);
}
