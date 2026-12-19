//! How Pacer is used, in the form PostHog takes. No profile of a person is made of it, and
//! no place looked up by the address it came from.

use pacer_domain::UtcMs;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::daily::Event;
use crate::scrub::clean_all;
use crate::time::rfc3339;

const USUAL_HOST: &str = "https://us.i.posthog.com";

/// Where it goes. The token is public: it can add events and read none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostHog {
    token: String,
    pub url: String,
}

impl PostHog {
    /// `host` can be left out.
    pub fn read(token: &str, host: &str) -> Option<Self> {
        let token = token.trim();
        let host = match host.trim().trim_end_matches('/') {
            "" => USUAL_HOST,
            host => host,
        };
        let is_one = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        let is_fine = !token.is_empty() && token.bytes().all(is_one);
        (is_fine && host.starts_with("https://")).then(|| Self {
            token: token.to_owned(),
            url: format!("{host}/batch/"),
        })
    }
}

/// An event with the id it keeps however often it is sent, by which PostHog knows it again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Told {
    pub id: String,
    #[serde(flatten)]
    pub event: Event,
}

/// Whatever is in `events`, this is the one way out, and here it is cleaned. The ids are
/// ours, and look like those that are taken out.
pub fn batch(to: &PostHog, who: &str, at: UtcMs, events: &[Told], home: &str) -> Vec<u8> {
    let events = events.iter().map(|told| {
        let properties = Value::Object(told.event.properties.clone());
        let mut properties = clean_all(properties, home);
        properties["distinct_id"] = json!(who);
        json!({
            "event": told.event.name,
            "uuid": told.id,
            "timestamp": rfc3339(at),
            "properties": properties,
        })
    });
    let events: Vec<Value> = events.collect();
    json!({ "api_key": to.token, "batch": events })
        .to_string()
        .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_has_a_token_and_maybe_a_host() {
        let url = |token, host| PostHog::read(token, host).map(|it| it.url);
        assert_eq!(
            url("phc_abc", "").as_deref(),
            Some("https://us.i.posthog.com/batch/")
        );
        assert_eq!(
            url("phc_abc", "https://eu.example/").as_deref(),
            Some("https://eu.example/batch/")
        );
        assert_eq!(url("", ""), None);
        assert_eq!(url("phc abc", ""), None);
        assert_eq!(url("phc_abc", "http://eu.example"), None);
    }
}
