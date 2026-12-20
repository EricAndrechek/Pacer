//! Where Claude Desktop keeps its sessions too.

use serde::Serialize;
use serde_json::Value;

use super::SettingValue;
use super::fields::Fields;
use crate::{Extras, Invalid};

/// Of one computer. Somebody who starts a second Claude Desktop says where it keeps what is
/// its, and nothing on the disk tells where that was. The usual place is never among them.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DesktopFolders {
    pub folders: Vec<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingValue for DesktopFolders {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        Ok(Self {
            folders: fields.folders("folders")?,
            extras: fields.others(),
        })
    }
}
