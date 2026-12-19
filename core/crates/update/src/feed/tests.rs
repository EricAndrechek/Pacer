use super::*;
use crate::testing::{HOUR, NOW, feed, release};

/// As it is shown in `core/docs/update-feed.md`. A machine out there may be years old,
/// so this text must go on being read.
const EXAMPLE: &str = r#"{
  "format": 1,
  "channel": "stable",
  "issued": 1800000000000,
  "expires": 1807776000000,
  "releases": [
    {
      "version": "0.3.0",
      "published": 1800000000000,
      "rollout_hours": 48,
      "minimum": "0.2.0",
      "builds": {
        "linux-aarch64": {
          "url": "https://example.com/core-v0.3.0/pacer-linux-aarch64",
          "size": 8123456,
          "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
        }
      }
    },
    {
      "version": "0.2.1",
      "published": 1799000000000,
      "rollout_hours": 0,
      "pulled": true,
      "builds": {}
    }
  ]
}
"#;

#[test]
fn the_example_is_read_and_written_back() {
    let feed = Feed::read(EXAMPLE.as_bytes()).unwrap();
    assert_eq!(feed.releases[0].minimum, Some("0.2.0".parse().unwrap()));
    assert!(feed.releases[1].pulled);
    assert_eq!(feed.write().unwrap(), EXAMPLE);
}

#[test]
fn what_a_later_pacer_adds_is_no_trouble() {
    let later = EXAMPLE.replace("\"version\"", "\"notes\": {\"en\": \"…\"}, \"version\"");
    assert!(Feed::read(later.as_bytes()).is_ok());
    let format = EXAMPLE.replace("\"format\": 1", "\"format\": 2, \"surprise\": []");
    assert_eq!(Feed::read(format.as_bytes()), Err(UpdateError::FeedTooNew));
    for broken in ["", "{}", "[]", "{\"format\": 1}", "\u{0}"] {
        let read = Feed::read(broken.as_bytes());
        assert_eq!(read, Err(UpdateError::FeedUnreadable), "{broken}");
    }
}

#[test]
fn a_hash_is_what_sha256sum_prints() {
    let text = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    assert_eq!(Sha256::of(b"test").to_string(), text);
    assert_eq!(Sha256::try_from(text.to_owned()), Ok(Sha256::of(b"test")));
    for wrong in [
        "",
        "9f86",
        &text.replace('9', "g"),
        &text.replace("9f", "é"),
    ] {
        assert!(Sha256::try_from(wrong.to_owned()).is_err(), "{wrong}");
    }
}

#[test]
fn turns_are_spread_over_the_hours_and_stay() {
    let mut release = release("0.2.0", "", b"");
    release.published = NOW;
    release.rollout_hours = 10;
    let mut per_hour = [0; 10];
    for machine in 0..10_000 {
        let machine = machine.to_string();
        let turn = release.turn(&machine);
        assert_eq!(turn, release.turn(&machine));
        per_hour[((turn.0 - NOW.0) / HOUR) as usize] += 1;
    }
    assert!(
        per_hour.iter().all(|n| (850..1150).contains(n)),
        "{per_hour:?}"
    );

    let first = |release: &Release| {
        (0..10_000)
            .min_by_key(|machine: &i32| release.turn(&machine.to_string()))
            .unwrap()
    };
    let before = first(&release);
    release.version = "0.3.0".parse().unwrap();
    assert_ne!(
        before,
        first(&release),
        "not the same machines first each time"
    );
    release.rollout_hours = 0;
    assert_eq!(release.turn("1"), NOW);
}

#[test]
fn mistakes_are_found_before_signing() {
    let good = || {
        let url = |version| format!("https://example.com/{version}/pacer");
        feed(vec![
            release("0.3.0", &url("0.3.0"), b"new"),
            release("0.2.0", &url("0.2.0"), b"old"),
        ])
    };
    assert_eq!(good().problems(), Vec::<String>::new());
    let wrong: [fn(&mut Feed); 10] = [
        |feed| feed.channel = "Stable 2".into(),
        |feed| feed.expires = feed.issued,
        |feed| feed.releases.reverse(),
        |feed| feed.releases[1].version = feed.releases[0].version,
        |feed| feed.releases[0].minimum = Some("0.4.0".parse().unwrap()),
        |feed| feed.releases[0].published.0 += 1,
        |feed| feed.releases[0].builds.clear(),
        |feed| build(feed).url = "http://example.com/pacer".into(),
        |feed| build(feed).size = 0,
        |feed| build(feed).url = "https://example.com/0.2.0/pacer".into(),
    ];
    for (index, spoil) in wrong.iter().enumerate() {
        let mut feed = good();
        spoil(&mut feed);
        assert_eq!(feed.problems().len(), 1, "{index}: {:?}", feed.problems());
    }
}

fn build(feed: &mut Feed) -> &mut Build {
    feed.releases[0].builds.get_mut(&target()).unwrap()
}
