//! What the API calls a limit.

use pacer_domain::{LimitReading, LimitScope};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// A window that had a field of its own before limits were a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowName {
    /// The window's id in readings, and its `identity` here.
    pub window: &'static str,
    /// Its field in `limits`, and how its fields in `/v1/accounts` begin.
    pub field: &'static str,
    pub label: &'static str,
    pub group: &'static str,
}

/// In the order they are listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowNames(Vec<WindowName>);

impl WindowNames {
    pub fn new(names: impl IntoIterator<Item = WindowName>) -> Self {
        Self(names.into_iter().collect())
    }

    /// The name of a window that has a field of its own.
    pub fn own(&self, reading: &LimitReading) -> Option<&WindowName> {
        let is_whole = reading.scope_of.is_none();
        let mut names = self.0.iter();
        names.find(|name| is_whole && name.window == reading.window.as_str())
    }

    /// Where in the list of those a window comes.
    pub fn place(&self, reading: &LimitReading) -> Option<usize> {
        let own = self.own(reading)?;
        self.0.iter().position(|name| name == own)
    }

    /// `window|model|group`, which stays the same from reading to reading.
    pub fn identity(&self, reading: &LimitReading) -> String {
        if let Some(own) = self.own(reading) {
            return own.window.to_owned();
        }
        let window = reading.window.as_str();
        let of = reading.scope_of.as_deref().unwrap_or_default();
        match reading.scope {
            LimitScope::Model => format!("{window}|{of}|"),
            _ => format!("{window}||{of}"),
        }
    }

    pub fn label(&self, reading: &LimitReading) -> String {
        if let Some(own) = self.own(reading) {
            return own.label.to_owned();
        }
        // What it counts says more than what the window is called, unless that is only
        // a number.
        let is_number = |of: &&str| of.chars().all(|c| c.is_ascii_digit());
        let of = reading.scope_of.as_deref().filter(|of| !is_number(of));
        let label = of.or(reading.label.as_deref());
        label.unwrap_or(reading.window.as_str()).to_owned()
    }

    /// The word for how long it is, as clients take the length from it.
    pub fn group(&self, reading: &LimitReading) -> String {
        if let Some(own) = self.own(reading) {
            return own.group.to_owned();
        }
        let group = match reading.length_ms {
            Some(length) if length <= DAY_MS => "session",
            Some(length) if length > 27 * DAY_MS => "monthly",
            _ => "weekly",
        };
        group.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn names() -> WindowNames {
        WindowNames::new([WindowName {
            window: "week",
            field: "week",
            label: "Week",
            group: "weekly",
        }])
    }

    fn reading(fields: &Value) -> LimitReading {
        let mut reading = json!({ "provider": "agent", "writer": "w1", "at": 0, "source": "plugin",
            "window_kind": "fixed", "scope": "account" });
        let all = reading.as_object_mut().unwrap();
        all.extend(fields.as_object().unwrap().clone());
        serde_json::from_value(reading).unwrap()
    }

    #[test]
    fn a_window_with_a_field_of_its_own_keeps_its_names() {
        let reading = reading(&json!({ "window": "week", "label": "7d" }));
        let names = names();
        assert_eq!(names.place(&reading), Some(0));
        assert_eq!(names.identity(&reading), "week");
        assert_eq!(names.label(&reading), "Week");
    }

    #[test]
    fn any_other_is_called_by_what_it_counts() {
        let names = names();
        for (fields, identity, label, group) in [
            (
                json!({ "window": "week", "scope": "model", "scope_of": "Large", "label": "7d" }),
                "week|Large|",
                "Large",
                "weekly",
            ),
            (
                json!({ "window": "scoped", "scope": "model", "scope_of": "3", "label": "large-5" }),
                "scoped|3|",
                "large-5",
                "weekly",
            ),
            (
                json!({ "window": "daily", "scope": "group", "scope_of": "chat", "length_ms": DAY_MS }),
                "daily||chat",
                "chat",
                "session",
            ),
            (
                json!({ "window": "month", "length_ms": 31 * DAY_MS }),
                "month||",
                "month",
                "monthly",
            ),
        ] {
            let reading = reading(&fields);
            assert_eq!(names.place(&reading), None);
            assert_eq!(names.identity(&reading), identity);
            assert_eq!(names.label(&reading), label);
            assert_eq!(names.group(&reading), group);
        }
    }
}
