//! Where other programs ask Pacer.

use std::net::IpAddr;

use serde::Serialize;
use serde_json::Value;

use super::SettingValue;
use super::fields::Fields;
use crate::{Extras, Invalid};

/// The port of the local API, beside the socket that only its owner can use.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApiPort {
    pub on: bool,
    pub port: u16,
    /// An address of this computer, or a name of it.
    pub address: String,
    #[serde(flatten)]
    pub extras: Extras,
}

/// As the Mac app has had it, so that what was written for that finds this one too.
impl Default for ApiPort {
    fn default() -> Self {
        Self {
            on: false,
            port: 7223,
            address: "127.0.0.1".to_owned(),
            extras: Extras::default(),
        }
    }
}

impl ApiPort {
    /// Whether only programs of this computer get there. Of a name nobody can tell.
    pub fn is_for_this_computer(&self) -> bool {
        match self.address.parse::<IpAddr>() {
            Ok(address) => address.is_loopback(),
            Err(_) => self.address.eq_ignore_ascii_case("localhost"),
        }
    }

    /// `http://127.0.0.1:7223`
    pub fn url(&self) -> String {
        let Self { address, port, .. } = self;
        match address.contains(':') {
            true => format!("http://[{address}]:{port}"),
            false => format!("http://{address}:{port}"),
        }
    }
}

impl SettingValue for ApiPort {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let usual = Self::default();
        let port = match fields.whole("port")? {
            None => Some(usual.port),
            Some(port) => u16::try_from(port).ok().filter(|port| *port > 0),
        };
        let address = fields.text("address")?.unwrap_or(usual.address);
        let address = address.trim();
        Ok(Self {
            on: fields.on()?,
            port: port.ok_or(Invalid {
                field: "port",
                problem: "is not a number from 1 to 65535",
            })?,
            address: is_alone(address)
                .then(|| address.to_owned())
                .ok_or(Invalid {
                    field: "address",
                    problem: "is not an address or a name alone, such as 127.0.0.1",
                })?,
            extras: fields.others(),
        })
    }
}

/// Without `http://`, a port or brackets. Whether there is such a one is for the system to
/// say, at the moment that somebody listens there.
fn is_alone(address: &str) -> bool {
    let is_other = |c: char| c.is_whitespace() || c.is_control() || "/[]@?#".contains(c);
    // One colon is before a port. An address of IPv6 has more.
    !address.contains(is_other) && address.matches(':').count() != 1
}
