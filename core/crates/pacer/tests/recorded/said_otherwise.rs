//! Where this program's words are not the Mac app's, on purpose. The recorded cases are
//! the Mac app's and its tests read them too, so they stay as they were recorded. Both
//! the recorded line and the one that came are put into the same plain words before they
//! are compared, so that a difference nobody meant still shows.
//!
//! Included by the tests of the gate in `src/gate/tests.rs` and by the recorded cases
//! here.

pub fn line_in_our_words(line: &str) -> String {
    let mut line = without_note(line);
    let swaps = [
        (
            "(model auto: unknown — every window binds)",
            "(model not known, so every limit counts)",
        ),
        (
            "pacer: gate-only pacing — these numbers answer the user's question. They never \
             choose a model, fan-out width or scope; `pacer gate` decides when to stop.",
            "pacer: These numbers are for answering the user's question. Do not let them \
             decide which model to use, how many agents to start or what to leave out; \
             `pacer gate` says when to stop.",
        ),
        (
            "rotation: on — at this login's limit the account switcher moves sessions to a \
             login with room",
            "rotation: on — when this login is full, the account switcher moves sessions to \
             a login with room",
        ),
        (
            "A window is account-wide: every session on a login draws on it. With several \
             logins, no one login's % is the machine's capacity.",
            "Each limit belongs to a whole login: every session on that login uses the same \
             one. With several logins, no one login's percentage says how much the machine \
             can still do.",
        ),
        (" drawing on it now", " worked in the last 15 minutes"),
        (
            "  — binds one model, which Pacer does not know",
            "  — only for one model, and Pacer cannot tell which",
        ),
        (" · +0%/h now", ""),
        (" plan unknown · active login", " active login"),
        (" spent until ", " full until "),
    ];
    for (old, new) in swaps {
        line = line.replace(old, new);
    }
    line = line.replace("   plan unknown", "");
    line = match line.as_str() {
        "    room" => "    has room".to_owned(),
        "    room · rotation target" => "    has room · rotation target".to_owned(),
        "    spent" => "    full".to_owned(),
        other => other.to_owned(),
    };
    for (old, new) in [(" spent,", " full,"), (" spent", " full")] {
        if line.starts_with("other logins:") {
            line = line.replace(old, new);
        }
    }
    line = surrounded(&line, "model auto: detected ", [")", ""], |model| {
        format!("model {model}, found from the session")
    });
    line = surrounded(&line, "  — binds ", [" only"], |window| {
        format!("  — only for {window}")
    });
    line = ambiguous(&line);
    line = reset_line(&line);
    // How long a reading was followed, and how old it is, are told differently.
    line = without_part(&line, " · read for ", " · ");
    line = without_part(&line, " · read ", " ago");
    line
}

/// The note that says whose limits were judged, which the Mac app puts under a go only.
fn without_note(line: &str) -> String {
    for mark in [
        " accounts signed in and this session",
        " logins are signed in, and Pacer",
    ] {
        let Some(at) = line.find(mark) else { continue };
        let Some(start) = line[..at].rfind(" (") else {
            continue;
        };
        let digits = &line[start + 2..at];
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Some(end) = line[at..].find(')') else {
            continue;
        };
        return format!("{}{}", &line[..start], &line[at + end + 1..]);
    }
    line.to_owned()
}

/// `before X end` becomes `make(X)`, where `end` is the first of the marks that is there.
fn surrounded<const N: usize>(
    line: &str,
    before: &str,
    ends: [&str; N],
    make: impl Fn(&str) -> String,
) -> String {
    let Some(at) = line.find(before) else {
        return line.to_owned();
    };
    let rest = &line[at + before.len()..];
    for end in ends {
        let stop = if end.is_empty() {
            Some(rest.len())
        } else {
            rest.find(end)
        };
        if let Some(stop) = stop {
            let after = &rest[stop..];
            let after = after.strip_prefix(end).unwrap_or(after);
            // A `)` that closed the note stays.
            let keep = if end == ")" { ")" } else { "" };
            return format!("{}{}{keep}{after}", &line[..at], make(&rest[..stop]));
        }
    }
    line.to_owned()
}

fn ambiguous(line: &str) -> String {
    const OLD: &str = "model auto: ambiguous (";
    const TAIL: &str = ") — account-wide windows only; pass --model to gate on yours";
    let Some(at) = line.find(OLD) else {
        return line.to_owned();
    };
    let rest = &line[at + OLD.len()..];
    let Some(end) = rest.find(TAIL) else {
        return line.to_owned();
    };
    let models = rest[..end].replace(',', ", ");
    format!(
        "{}several models are running ({models}), so only limits that cover every model \
         count; pass --model to name yours{}",
        &line[..at],
        &rest[end + TAIL.len()..]
    )
}

/// `reset 10m ago (Wed 9:00 AM); not read since, then 99% used` is `reset 10m ago, was 99%`.
fn reset_line(line: &str) -> String {
    let Some(at) = line.find(" ago (") else {
        return line.to_owned();
    };
    let Some(then) = line.find("); not read since, then ") else {
        return line.to_owned();
    };
    let used = &line[then + "); not read since, then ".len()..];
    let Some(used) = used.strip_suffix("% used") else {
        return line.to_owned();
    };
    format!("{} ago, was {used}%", &line[..at])
}

fn without_part(line: &str, from: &str, to: &str) -> String {
    let Some(at) = line.find(from) else {
        return line.to_owned();
    };
    let rest = &line[at + from.len()..];
    let Some(end) = rest.find(to) else {
        return line.to_owned();
    };
    // The end belongs to the part when it is the last words of it (`ago`).
    let keep = if to == " · " { to } else { "" };
    let after = &rest[end + to.len()..];
    format!("{}{keep}{after}", &line[..at])
}
