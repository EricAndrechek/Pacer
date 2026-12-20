//! What somebody calls an account.

use pacer_domain::settings::SettingName;
use pacer_source_claude::mac;
use serde_json::json;

use super::{Left, NO_TIME, Wish, Wishes};
use crate::error::Result;
use crate::old::{ACCOUNTS, OldStore, filled};

/// The app had one name for each account, whoever gave it. Those that it made up itself and
/// those that it took from an account switcher are nobody's wish.
pub fn names(old: &OldStore, wishes: &mut Wishes) -> Result<()> {
    let of_the_switcher = mac::names_of_the_switcher(&old.home);
    let rows = old.rows(&ACCOUNTS, &["ZID", "ZDISPLAYNAME"], |row| {
        Ok((filled(row, 0)?, filled(row, 1)?))
    })?;
    for row in rows {
        let (Some(id), Some(name)) = row else {
            continue;
        };
        let name = name.trim();
        if mac::is_a_made_up_name(name, &id) {
            continue;
        }
        let is_it = |(of, alias): &(String, String)| *of == id && alias.trim() == name;
        if of_the_switcher.iter().any(is_it) {
            wishes.leave(Left::OfTheSwitcher, Some(name.to_owned()));
            continue;
        }
        match mac::account(&id) {
            Some(account) => {
                let setting = SettingName::AccountName(account);
                wishes.add(Wish::new(setting, json!({"name": name}), NO_TIME));
            }
            None => wishes.leave(Left::Unreadable, Some(name.to_owned())),
        }
    }
    Ok(())
}
