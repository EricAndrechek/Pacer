//! The Mac app's `TelemetryScrubberTests`, case by case, and then those of Linux. Each is a
//! real shape of text that has been, or could have been, in an error or a crash.

use serde_json::json;

use super::*;

fn scrubbed(text: &str) -> String {
    scrub(text, "/Users/alice")
}

#[test]
fn the_home_folder_becomes_a_tilde() {
    assert_eq!(
        scrubbed("couldn't open /Users/alice/.claude/projects/x.jsonl"),
        "couldn't open ~/.claude/projects/x.jsonl"
    );
}

#[test]
fn another_persons_path_loses_their_name_too() {
    assert_eq!(scrubbed("at /Users/bob/Library/Logs"), "at ~/Library/Logs");
}

#[test]
fn a_projects_folder_name_goes_and_the_path_around_it_stays() {
    assert_eq!(
        scrubbed("/Users/alice/.claude/projects/-Users-alice-Code-acme-api/abc.jsonl"),
        "~/.claude/projects/<project>/abc.jsonl"
    );
}

#[test]
fn emails_go() {
    assert_eq!(
        scrubbed("account somebody.name+tag@example.co.uk failed"),
        "account <email> failed"
    );
}

#[test]
fn tokens_and_keys_go() {
    for (text, expected) in [
        (
            "Authorization: Bearer abc.def-ghi_123",
            "Authorization: <redacted>",
        ),
        ("key sk-ant-oat01-AbCdEf123456 used", "key <redacted> used"),
        ("ghp_0123456789abcdefABCDEF", "<redacted>"),
        // Known by how they begin, with or without a digit.
        ("ghu_abcdefghijklmnopQRSTUV", "<redacted>"),
        ("ghr_abcdefghijklmnopQRSTUV", "<redacted>"),
        ("token xoxb-abcdefghijklmnop here", "token <redacted> here"),
        ("github_pat_11ABCDEFG0123456789", "<redacted>"),
    ] {
        assert_eq!(scrubbed(text), expected);
    }
}

#[test]
fn long_hex_and_base64_go_and_uuids_stay() {
    assert_eq!(
        scrubbed("hash 0123456789abcdef0123456789abcdef01"),
        "hash <redacted>"
    );
    assert_eq!(
        scrubbed("tok QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaA=="),
        "tok <redacted>"
    );
    let image = "image 33434d12-5757-3524-84da-a4caf748dab7";
    assert_eq!(scrubbed(image), image);
}

#[test]
fn ordinary_text_stays() {
    let text = "scan cycle took 1203 ms (phase: dailyRecompute) on macOS 15.4";
    assert_eq!(scrubbed(text), text);
}

#[test]
fn every_text_in_a_message_is_looked_at() {
    let message = json!({
        "path": "/Users/alice/x",
        "nested": { "email": "a@b.com" },
        "list": ["/Users/alice/y"],
        "n": 3,
        "/home/alice/acme": true,
    });
    let expected = json!({
        "path": "<path>",
        "nested": { "email": "<email>" },
        "list": ["<path>"],
        "n": 3,
        "<path>": true,
    });
    assert_eq!(clean_all(message, "/Users/alice"), expected);
}

#[test]
fn a_long_run_is_a_token_when_it_has_a_digit() {
    let token = "aB3dE6".repeat(10);
    assert!(scrubbed(&format!("key {token}")).contains("<redacted>"));
    for name in [
        "five_hour_pct+icon+seven_day_opus_pct+seven_day_pct",
        "PaceCardColumnsBodyForEachSlotConditionalContent",
    ] {
        assert_eq!(scrubbed(name), name);
    }
    assert!(scrubbed("sk-ant-api03-abcdefghijkl").contains("<redacted>"));
    assert!(scrubbed(&"a1b2c3d4e5".repeat(4)).contains("<redacted>"));
}

#[test]
fn a_home_folder_of_linux_goes_wherever_it_is() {
    for (text, home, expected) in [
        (
            "no /home/alice/.claude here",
            "/home/alice",
            "no ~/.claude here",
        ),
        (
            "no /home/bob/.claude here",
            "/home/alice",
            "no ~/.claude here",
        ),
        ("at /srv/people/alice/x", "/srv/people/alice", "at ~/x"),
        ("at /root/.claude", "/home/alice", "at ~/.claude"),
        ("at /root", "/root", "at ~"),
        ("at /rooted/x", "/home/alice", "at /rooted/x"),
        ("at /mnt/c/Users/Alice/x", "/home/alice", "at /mnt/c~/x"),
        // A container's, which is no reason to lose every slash.
        ("a/b", "/", "a/b"),
        ("a b", "", "a b"),
        ("x/-home-alice-acme/y", "/", "x/<project>/y"),
        ("x/-root-acme/y", "/", "x/<project>/y"),
    ] {
        assert_eq!(scrub(text, home), expected, "{text}");
    }
}

#[test]
fn a_message_has_no_paths_no_ids_and_no_stories() {
    for (text, expected) in [
        ("opening /srv/acme/app.db failed", "opening <path> failed"),
        ("opening ~/acme failed", "opening <path> failed"),
        ("\"/opt/acme\"", "\"<path>\""),
        (
            "session 0a1b2c3d-4e5f-4061-8293-A4B5C6D7E8F9 ended",
            "session <id> ended",
        ),
        // Those that are ours.
        (
            "crates/daemon/src/follow.rs:12",
            "crates/daemon/src/follow.rs:12",
        ),
        ("3/4 of it", "3/4 of it"),
        ("<pacer::x as y>::z", "<pacer::x as y>::z"),
        ("2026-12-19T01:02:03.004Z", "2026-12-19T01:02:03.004Z"),
        ("1.2.3", "1.2.3"),
        ("", ""),
    ] {
        assert_eq!(clean(text, "/home/alice"), expected);
    }
    let long = clean(&"word ".repeat(100), "/");
    assert_eq!(long.chars().count(), LONGEST + 1);
    assert!(long.ends_with('…'));
    // Cut between two letters and not inside one.
    assert!(clean(&"é".repeat(300), "/").starts_with("éé"));
}

#[test]
fn no_text_is_too_odd() {
    for text in [
        "@",
        "@@",
        "a@",
        "@b.com",
        "a@b",
        "a@.com",
        "Bearer",
        "Bearer ",
        "/",
        "~",
        "sk-",
        "-Users-",
        "é@é.éé",
        "\u{0}",
        "🦀",
    ] {
        assert_eq!(clean(text, "/home/alice"), text);
    }
}
