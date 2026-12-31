//! Where Claude Desktops are that nobody finds without being told.

use std::collections::BTreeSet;
use std::path::Path;

use pacer_domain::settings::SettingName;
use serde_json::json;

use super::{Left, NO_TIME, Wish, Wishes, written_out};
use crate::preferences::{DESKTOP_LOGINS, DESKTOPS, DESKTOPS_SEEN, Preferences, Word};

/// Both those that somebody named and those that the app saw running and remembered: without
/// them what was done there would not be counted any more, and nobody would hear of it. Also
/// one that is not there now, as its disk may come back.
pub fn folders(said: &Preferences, home: &Path, wishes: &mut Wishes) {
    let mut folders = BTreeSet::new();
    let named = said.texts(DESKTOPS).iter().map(|it| it.trim());
    for folder in named.filter(|it| !it.is_empty()) {
        match written_out(folder, home) {
            Some(whole) => drop(folders.insert(whole)),
            None => wishes.leave(Left::Unreadable, Some(folder.to_owned())),
        }
    }
    for (folder, config) in said.named(DESKTOPS_SEEN) {
        if Path::new(folder).is_absolute() && !is_found_anyway(Path::new(folder), home) {
            folders.insert(folder.to_owned());
        }
        // Its Claude Code keeps its transcripts there, and only whoever has the same
        // `CLAUDE_CONFIG_DIR` reads them.
        if let Word::Text(config) = config
            && !config.is_empty()
            && ![".claude", ".config/claude"]
                .map(|it| home.join(it))
                .contains(&config.into())
        {
            wishes.leave(Left::OfDesktops, Some(config.clone()));
        }
    }
    if !folders.is_empty() {
        let value = json!({"folders": folders});
        wishes.add(Wish::new(SettingName::DesktopFolders, value, NO_TIME));
    }
}

/// Whether Claude Desktop's logins are read. The app read them where somebody turned that on,
/// and the daemon asks the keychain for Desktop's key once more then. Off is as if nothing was
/// said.
pub fn logins(said: &Preferences, wishes: &mut Wishes) {
    if said.flag(DESKTOP_LOGINS) == Some(true) {
        wishes.add(Wish::new(SettingName::OnlineDesktop, json!(true), NO_TIME));
    }
}

/// One in the usual place, by the usual name.
fn is_found_anyway(folder: &Path, home: &Path) -> bool {
    let name = folder.file_name().unwrap_or_default();
    folder.parent() == Some(&home.join("Library/Application Support"))
        && name.as_encoded_bytes().starts_with(b"Claude")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::said;

    #[test]
    fn they_are_taken_as_whole_paths_and_only_where_nobody_finds_them() {
        let home = Path::new("/home/alex");
        let text = |text: &str| Word::Text(text.to_owned());
        let named = [
            "~/desk",
            " /work/desk ",
            "",
            "desk",
            "~sam/desk",
            "/work/desk",
        ];
        let seen = [
            ("/home/alex/Library/Application Support/Claude-Acme", ""),
            (
                "/home/alex/Library/Application Support/Acme",
                "/home/alex/.claude",
            ),
            ("/work/other", "/work/other-config"),
        ];
        let seen = seen.map(|(folder, config)| (folder.to_owned(), text(config)));
        let said = said([
            (DESKTOPS, Word::Texts(named.map(str::to_owned).into())),
            (DESKTOPS_SEEN, Word::Named(seen.into())),
        ]);
        let mut wishes = Wishes::default();
        folders(&said, home, &mut wishes);
        let wish = &wishes.all[&SettingName::DesktopFolders];
        let expected = [
            "/home/alex/Library/Application Support/Acme",
            "/home/alex/desk",
            "/work/desk",
            "/work/other",
        ];
        assert_eq!(wish.value, json!({"folders": expected}));
        let left = |names: &[&str]| names.iter().map(|it| Some((*it).to_owned())).collect();
        let expected = [
            (Left::Unreadable, left(&["desk", "~sam/desk"])),
            (Left::OfDesktops, left(&["/work/other-config"])),
        ];
        assert_eq!(wishes.left, expected.into());

        let mut none = Wishes::default();
        folders(&Preferences::default(), home, &mut none);
        assert!(none.all.is_empty() && none.left.is_empty());
    }

    #[test]
    fn desktops_logins_are_read_where_the_app_read_them() {
        for (word, expected) in [(true, Some(json!(true))), (false, None)] {
            let mut wishes = Wishes::default();
            logins(&said([(DESKTOP_LOGINS, Word::Flag(word))]), &mut wishes);
            let wish = wishes.all.get(&SettingName::OnlineDesktop);
            assert_eq!(wish.map(|wish| wish.value.clone()), expected);
        }
        let mut none = Wishes::default();
        logins(&Preferences::default(), &mut none);
        assert!(none.all.is_empty());
    }
}
