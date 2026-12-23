//! What a menu bar, or a tray, shows of Pacer.

use serde::Serialize;
use serde_json::Value;

use super::SettingValue;
use super::fields::{Fields, there};
use crate::{Extras, Invalid};

/// Of every computer: somebody who chose what they see at a glance wants it on the next one
/// too. Every field is for a client to read as far as it understands it, and where one is
/// missing a client has its own. So a tray of another system takes the chips it can draw,
/// and a field that only one client has is kept for it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MenuBar {
    /// How the icon shows a limit: `gauge`, `ring`, `dot`, `rings`, or a newer word.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The `identity` of the limit whose use the icon shows, where it shows one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_limit: Option<String>,
    /// Those that the icon draws a ring for, from the outside in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rings: Option<Vec<String>>,
    /// What stands there, in this order. None at all is no item there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chips: Option<Vec<Chip>>,
    #[serde(flatten)]
    pub extras: Extras,
}

/// One thing in the menu bar.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chip {
    /// `icon`; `used`, how full `limit` is; `cost_today`, `tokens_today`, `model`. A word
    /// of a newer Pacer's is kept, and a client that does not know it shows nothing for it.
    pub show: String,
    /// Of `used`: a limit by its `identity`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<String>,
    /// Of this account always, whichever one is in use. As it is stored, `anthropic/…`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

/// The one word that needs a limit.
pub const USED: &str = "used";

impl SettingValue for MenuBar {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let chips = fields.objects("chips")?;
        let chips = chips.map(|chips| chips.into_iter().map(Chip::of).collect());
        Ok(Self {
            icon: fields.text("icon")?,
            icon_limit: fields.text("icon_limit")?,
            rings: fields.texts_if_said("rings")?,
            chips: chips.transpose()?,
            extras: fields.others(),
        })
    }
}

impl Chip {
    fn of(mut fields: Fields) -> Result<Self, Invalid> {
        let show = there("show", fields.text("show")?)?;
        let limit = fields.text("limit")?;
        if show == USED && limit.is_none() {
            return Err(Invalid {
                field: "chips",
                problem: "has one that shows how full a limit is and names none",
            });
        }
        Ok(Self {
            show,
            limit,
            account: fields.text("account")?,
            extras: fields.others(),
        })
    }
}
