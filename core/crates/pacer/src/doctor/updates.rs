//! Whether the daemon's looks for a newer version have been failing. Where it does not look,
//! there is nothing to say: what is written down is from before that was turned off.

use pacer_domain::UtcMs;

use super::Check;
use crate::open::Pacer;
use crate::setup::Here;
use crate::update;
use crate::update::trouble::{Trouble, since};

const ABOUT: &str = "updates";

pub fn look(here: &Here, pacer: Option<&Pacer>, now: UtcMs, checks: &mut Vec<Check>) {
    let Some(trouble) = Trouble::read(&here.data).filter(Trouble::is_to_say) else {
        return;
    };
    // Without a store nobody knows whether it is on, and the daemon does not look either.
    let is_on = pacer.is_some_and(|pacer| {
        update::Here::find().is_ok_and(|here| here.updates_itself(pacer.store.as_ref()))
    });
    if is_on {
        checks.push(finding(&trouble, now));
    }
}

fn finding(trouble: &Trouble, now: UtcMs) -> Check {
    let text = match since(now, trouble.since) {
        Some(how_long) => format!(
            "Pacer has not been able to update itself for {how_long}: {}.",
            trouble.why
        ),
        None => format!("Pacer could not update itself just now: {}.", trouble.why),
    };
    if trouble.refused {
        // Waiting does not change what a server sent that was not accepted.
        Check::todo(ABOUT, text)
            .run("pacer update")
            .run("curl -fsSL https://pacer.andrechek.com/install.sh | sh")
    } else {
        // A computer that is offline for a while is not broken.
        Check::note(
            ABOUT,
            format!("{text} It tries again every hour. Check the connection of this computer."),
        )
        .run("pacer update --check")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::State;

    #[test]
    fn a_refused_feed_is_something_to_do_and_a_missing_network_is_a_note() {
        let day = 24 * 60 * 60 * 1000;
        let mut trouble = Trouble {
            since: 0,
            failures: 3,
            refused: true,
            why: "what the server sent did not come from Pacer, so it was not installed".into(),
        };
        let check = finding(&trouble, UtcMs(3 * day));
        assert_eq!(check.state, State::Todo);
        assert!(
            check.text.contains("for 3 days") && check.text.contains("did not come from Pacer")
        );
        assert!(!check.run.is_empty());
        assert!(
            finding(&trouble, UtcMs(60_000))
                .text
                .starts_with("Pacer could not update itself just now: what the server sent")
        );
        trouble.refused = false;
        assert_eq!(finding(&trouble, UtcMs(3 * day)).state, State::Note);
    }
}
