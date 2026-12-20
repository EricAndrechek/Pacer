//! The local API: its port, which is a setting, and its token, which is in none.

use std::io;

use pacer_domain::SettingChange;
use pacer_domain::settings::{ApiPort, SettingName, SettingValue};
use pacer_ports::Secret;
use serde_json::json;

use super::{Left, NO_TIME, Said, Wish, Wishes};
use crate::preferences::{API, API_ADDRESS, API_PORT, Preferences};

/// Where the token of this Pacer's own API is kept. Not in the store, which is copied and
/// shown.
pub trait TokenPlace {
    /// `Err` where there is one that nobody can use.
    fn read(&self) -> Result<Option<Secret>, String>;
    /// Whether it could be one here.
    fn takes(&self, token: &Secret) -> bool;
    fn put(&self, token: &Secret) -> io::Result<()>;
}

/// Only where somebody had switched it on, and then as it was: who could reach it, and
/// whether they needed a token, was theirs to say.
pub fn api<'a>(said: &'a Preferences, place: &dyn TokenPlace, wishes: &mut Wishes<'a>) {
    if said.flag(API) != Some(true) {
        return;
    }
    let usual = ApiPort::default();
    // The app took the usual one too for what is no port, and for an empty address.
    let port = said
        .number(API_PORT)
        .filter(|port| (1.0..=65_535.0).contains(port));
    let port = port.map_or(usual.port, |port| port as u16);
    let address = said.text(API_ADDRESS).map(str::trim);
    let address = address.filter(|it| !it.is_empty());
    let address = address.unwrap_or(&usual.address);
    let value = json!({"on": true, "port": port, "address": address});
    let token = said.api_token();
    // All of it or nothing: without its token it would be open to everybody, and at another
    // address nobody would find it.
    let can_be = SettingName::ApiPort.settle(&value).is_ok();
    if !can_be || token.is_some_and(|token| !place.takes(token)) {
        return wishes.leave(Left::Api, None);
    }
    wishes.add(Wish::new(SettingName::ApiPort, value, NO_TIME));
    wishes.token = token;
}

/// What to do about the token.
pub enum Token<'a> {
    Put(&'a Secret),
    /// It is so already, or there is nothing to say of it.
    Holds,
    Otherwise,
    /// The app has one, and here it is open without.
    Without,
}

impl<'a> Token<'a> {
    /// It comes with the port, once. A file does not tell who wrote it, nor that there was one:
    /// so what is there stays, and where there is none any more it stays away.
    pub(super) fn of(wishes: &Wishes<'a>, said: &Said, place: &dyn TokenPlace) -> Self {
        if !wishes.all.contains_key(&SettingName::ApiPort) {
            return Self::Holds;
        }
        match (wishes.token, place.read()) {
            (None, Ok(None)) => Self::Holds,
            (Some(token), Ok(Some(here))) if here.expose() == token.expose() => Self::Holds,
            (_, Ok(Some(_)) | Err(_)) => Self::Otherwise,
            (Some(token), Ok(None)) => match said.0.get(&SettingName::ApiPort) {
                None => Self::Put(token),
                Some(port) if is_on(port) => Self::Without,
                Some(_) => Self::Holds,
            },
        }
    }
}

fn is_on(port: &SettingChange) -> bool {
    let port = port.value.as_ref().map(ApiPort::read);
    port.is_some_and(|port| port.is_ok_and(|port| port.on))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::preferences::{API_TOKEN, Word, said};

    /// One that takes no token with a space in it.
    struct Place;

    impl TokenPlace for Place {
        fn read(&self) -> Result<Option<Secret>, String> {
            Ok(None)
        }

        fn takes(&self, token: &Secret) -> bool {
            !token.expose().contains(' ')
        }

        fn put(&self, _: &Secret) -> io::Result<()> {
            Ok(())
        }
    }

    fn text(text: &str) -> Word {
        Word::Text(text.to_owned())
    }

    /// The setting and the token that these make, and whether it was left out.
    fn made<const N: usize>(words: [(&'static str, Word); N]) -> (Option<Value>, String, bool) {
        let (said, mut wishes) = (said(words), Wishes::default());
        api(&said, &Place, &mut wishes);
        let token = wishes.token.map(|it| it.expose().to_owned());
        let is_left = wishes.left.contains_key(&Left::Api);
        let port = wishes.all.remove(&SettingName::ApiPort);
        (port.map(|it| it.value), token.unwrap_or_default(), is_left)
    }

    fn port(port: u16, address: &str) -> Option<Value> {
        Some(json!({"on": true, "port": port, "address": address}))
    }

    #[test]
    fn it_is_taken_as_it_was_and_only_where_it_was_on() {
        let on = || (API, Word::Flag(true));
        let token = || (API_TOKEN, text("acme-token"));
        assert_eq!(made([token()]), (None, String::new(), false));
        let off = (API, Word::Flag(false));
        assert_eq!(made([off, token()]), (None, String::new(), false));
        // As somebody has it who only switched it on.
        let usual = (port(7223, "127.0.0.1"), String::new(), false);
        assert_eq!(made([on()]), usual);
        let empty = [on(), (API_TOKEN, text(" ")), (API_ADDRESS, text(" "))];
        assert_eq!(made(empty), usual);
        assert_eq!(made([on(), (API_PORT, Word::Number(70_000.0))]), usual);

        let all = [
            (API, text("YES")),
            (API_PORT, text("8080")),
            (API_ADDRESS, text(" 0.0.0.0 ")),
            (API_TOKEN, text(" acme-token\n")),
        ];
        let expected = (port(8080, "0.0.0.0"), "acme-token".to_owned(), false);
        assert_eq!(made(all), expected);
        for address in ["localhost", "::1", "::", "mac.example"] {
            let made = made([on(), (API_ADDRESS, text(address))]);
            assert_eq!(made.0, port(7223, address));
        }
    }

    #[test]
    fn what_cannot_be_said_here_is_left_out_with_all_of_it() {
        for address in ["http://127.0.0.1", "127.0.0.1:7223", "[::1]"] {
            let words = [
                (API, Word::Flag(true)),
                (API_ADDRESS, text(address)),
                (API_TOKEN, text("acme-token")),
            ];
            assert_eq!(made(words), (None, String::new(), true), "{address}");
        }
        let words = [(API, Word::Flag(true)), (API_TOKEN, text("two words"))];
        assert_eq!(made(words), (None, String::new(), true));
    }
}
