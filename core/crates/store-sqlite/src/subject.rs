//! What a stored record is about, as one text that no other subject has.

use pacer_domain::{Fact, LoginId, ProviderId, SessionId, WriterId};
use serde::Serialize;

fn text(parts: impl Serialize) -> String {
    serde_json::to_string(&parts).unwrap_or_default() // a list of texts is always JSON
}

pub fn session(provider: &ProviderId, session: &SessionId) -> String {
    text(("session", provider, session))
}

pub fn login(provider: &ProviderId, writer: &WriterId, login: Option<&LoginId>) -> String {
    text(("login", provider, writer, login))
}

pub fn folder(writer: &WriterId, folder: &str) -> String {
    text(("folder", writer, folder))
}

/// Totals of no session are about the provider's work as a whole.
pub fn work_of(provider: &ProviderId) -> String {
    text(("work", provider))
}

/// What records are looked up by. `None` for those nobody looks up.
pub fn of(fact: &Fact) -> Option<String> {
    Some(match fact {
        Fact::Session(event) => session(&event.provider, &event.session),
        Fact::Account(link) => match &link.session {
            Some(id) => session(&link.provider, id),
            None => login(&link.provider, &link.writer, link.login.as_ref()),
        },
        Fact::Folder(look) => folder(&look.writer, &look.folder),
        // It has no part in what is counted.
        Fact::Total(total) if !total.counted => return None,
        Fact::Total(total) => match &total.session {
            Some(id) => session(&total.provider, id),
            None => work_of(&total.provider),
        },
        Fact::Request(_) | Fact::Limit(_) | Fact::Error(_) | Fact::Machine(_) => return None,
    })
}
