//! Settings that turn plugins or the statusline off. Claude Code then says nothing, and
//! neither does what Pacer put there: somebody has to look.

use serde_json::Value;

use super::{Plugin, STATUSLINE};

/// What one settings file keeps from working, and by which entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    pub plugins: Option<&'static str>,
    pub statusline: Option<&'static str>,
}

impl Policy {
    pub fn is_any(&self) -> bool {
        self.plugins.is_some() || self.statusline.is_some()
    }
}

/// `managed` are an organization's, where some entries mean what they do not mean in a
/// person's own. `folder` is our marketplace.
///
/// Each was tried with 2.1.321 and 2.1.353. A file that is no JSON keeps nothing from
/// working as far as anyone can say.
pub fn what_is_off(text: &str, managed: bool, folder: &str) -> Policy {
    let value: Value = serde_json::from_str(text).unwrap_or_default();
    let is_on = |key: &str| value[key].as_bool() == Some(true);
    let mut policy = Policy::default();
    if is_on("disableAllHooks") {
        policy.plugins = Some("disableAllHooks");
        policy.statusline = Some("disableAllHooks");
    }
    if !managed {
        return policy;
    }
    if is_on("allowManagedHooksOnly") {
        policy.plugins = Some("allowManagedHooksOnly");
        policy.statusline = Some("allowManagedHooksOnly");
    }
    // Of whatever it lists, the plugin is off: seen with `skills` alone.
    let locked = &value["strictPluginOnlyCustomization"];
    let is_locked =
        locked.as_bool() == Some(true) || locked.as_array().is_some_and(|it| !it.is_empty());
    // Ours is a folder. A pattern for folders may be one for ours: nothing here can say,
    // and the silence tells.
    let is_ours = |it: &Value| it["source"] == "directory" && it["path"] == folder;
    let may_be_ours = |it: &Value| is_ours(it) || it["source"] == "pathPattern";
    let has = |key: &str, what: &dyn Fn(&Value) -> bool| {
        value[key].as_array().map(|list| list.iter().any(what))
    };
    let is_unknown = has("strictKnownMarketplaces", &may_be_ours) == Some(false);
    let is_blocked = has("blockedMarketplaces", &is_ours) == Some(true);
    let refused = value["enabledPlugins"][Plugin::Readings.key()].as_bool() == Some(false);
    for (is_off, key) in [
        (is_unknown, "strictKnownMarketplaces"),
        (is_blocked, "blockedMarketplaces"),
        (is_on("disableSideloadFlags"), "disableSideloadFlags"),
        (is_locked, "strictPluginOnlyCustomization"),
        (refused, "enabledPlugins"),
    ] {
        if is_off && policy.plugins.is_none() {
            policy.plugins = Some(key);
        }
    }
    // The organization's own line goes before the person's.
    if !value[STATUSLINE].is_null() && policy.statusline.is_none() {
        policy.statusline = Some(STATUSLINE);
    }
    policy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_entry_that_was_seen_to_turn_something_off() {
        let plugins = |text: &str, managed| what_is_off(text, managed, "/home/sam/pacer").plugins;
        let line = |text: &str, managed| what_is_off(text, managed, "/home/sam/pacer").statusline;
        for (text, key, line_too) in [
            (r#"{"disableAllHooks":true}"#, "disableAllHooks", true),
            (
                r#"{"allowManagedHooksOnly":true}"#,
                "allowManagedHooksOnly",
                true,
            ),
            (
                r#"{"strictKnownMarketplaces":[]}"#,
                "strictKnownMarketplaces",
                false,
            ),
            (
                r#"{"strictKnownMarketplaces":[{"source":"github","repo":"acme/plugins"}]}"#,
                "strictKnownMarketplaces",
                false,
            ),
            (
                r#"{"blockedMarketplaces":[{"source":"directory","path":"/home/sam/pacer"}]}"#,
                "blockedMarketplaces",
                false,
            ),
            (
                r#"{"disableSideloadFlags":true}"#,
                "disableSideloadFlags",
                false,
            ),
            (
                r#"{"strictPluginOnlyCustomization":["skills"]}"#,
                "strictPluginOnlyCustomization",
                false,
            ),
            (
                r#"{"enabledPlugins":{"pacer-readings@pacer-local":false}}"#,
                "enabledPlugins",
                false,
            ),
        ] {
            assert_eq!(plugins(text, true), Some(key), "{text}");
            assert_eq!(line(text, true), line_too.then_some(key), "{text}");
        }
        for text in [
            r#"{"strictPluginOnlyCustomization":[]}"#,
            r#"{"strictKnownMarketplaces":[{"source":"directory","path":"/home/sam/pacer"}]}"#,
            r#"{"strictKnownMarketplaces":[{"source":"pathPattern","pathPattern":"^/home/"}]}"#,
            r#"{"blockedMarketplaces":[{"source":"github","repo":"acme/plugins"}]}"#,
        ] {
            assert_eq!(plugins(text, true), None, "{text}");
        }
        assert_eq!(plugins(r#"{"allowManagedHooksOnly":true}"#, false), None);
        assert_eq!(
            line(r#"{"disableAllHooks":true}"#, false),
            Some("disableAllHooks")
        );
        assert_eq!(
            line(r#"{"statusLine":{"type":"command"}}"#, true),
            Some("statusLine")
        );
        for text in ["", "no", "[]", "{}", r#"{"disableAllHooks":"yes"}"#] {
            assert!(!what_is_off(text, true, "").is_any(), "{text}");
        }
    }
}
