//! What the service will ask for and tell by itself, for the person to know before they say
//! yes to one. All of it is on until somebody turns it off, so it is said here and not only
//! where it can be turned off. Short: it is read by somebody who knows nothing of Pacer.

use super::{Here, Plan, Service};
use crate::setup::is_in_app;
use crate::{online, reports};

/// `None` without a service of this program's, as no command does any of this.
pub fn sending(here: &Here, plan: &Plan) -> Option<Vec<&'static str>> {
    let is_other = match plan.service {
        Service::None | Service::Impossible(_) | Service::InVain(_) => true,
        // Of the other program's it was said when that was set up.
        Service::OfTheApp => !is_in_app(),
        _ => false,
    };
    if is_other {
        return None;
    }
    let asks = online::will_ask(&here.places);
    let tells = plan.telemetry_off.is_none() && reports::is_told(&here.places);
    let lines = lines(asks, tells, is_in_app());
    Some(lines).filter(|lines| !lines.is_empty())
}

/// `asks`: for limits, which only a login can be asked with, and for prices.
fn lines(asks: [bool; 2], tells: bool, is_in_app: bool) -> Vec<&'static str> {
    let asked: &[_] = match asks {
        [true, true] => &[
            "The service asks Anthropic how full your limits are, with Claude Code's own login,",
            "and pacer.andrechek.com for new prices. `pacer online` turns each off.",
        ],
        [true, false] => &[
            "The service asks Anthropic how full your limits are, with Claude Code's own login.",
            "`pacer online` turns that off.",
        ],
        [false, true] => {
            &["The service asks pacer.andrechek.com for new prices. `pacer online` turns that off."]
        }
        [false, false] => &[],
    };
    if !tells {
        return asked.to_vec();
    }
    let first = match asked {
        [] => "The service tells Pacer's makers when Pacer crashes, and once a day how it is used:",
        _ => "It tells Pacer's makers when Pacer crashes, and once a day how it is used:",
    };
    let told = [
        first,
        "version, plan, tokens and costs, never prompts, files, project names or who you are.",
        match is_in_app {
            true => {
                "`pacer telemetry` shows all of it, and Pacer's Settings turn it off, under Privacy."
            }
            false => "`pacer telemetry` shows all of it and turns it off.",
        },
    ];
    [asked, &told].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_is_on_and_nothing_else() {
        let all = lines([true, true], true, false);
        assert_eq!(
            all.join("\n"),
            "\
The service asks Anthropic how full your limits are, with Claude Code's own login,
and pacer.andrechek.com for new prices. `pacer online` turns each off.
It tells Pacer's makers when Pacer crashes, and once a day how it is used:
version, plan, tokens and costs, never prompts, files, project names or who you are.
`pacer telemetry` shows all of it and turns it off."
        );
        let in_app = lines([true, true], true, true);
        assert!(
            in_app
                .last()
                .unwrap()
                .ends_with("turn it off, under Privacy.")
        );
        assert!(lines([false, false], false, false).is_empty());
        // In a build without an address, as everybody's own is.
        let untold = lines([true, true], false, false).concat();
        assert!(!untold.contains("tells"));
        let only_told = lines([false, false], true, false);
        assert!(only_told[0].starts_with("The service tells "));
        for login in [true, false] {
            let text = lines([login, true], true, false).concat();
            assert_eq!(text.contains("login"), login);
        }
    }
}
