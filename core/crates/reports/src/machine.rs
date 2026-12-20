//! What every message says of the computer: what kind it is, and nothing that tells it from
//! another of that kind.

use pacer_domain::MachineObservation;
use serde::Serialize;

use crate::words::{Distribution, Kind, Libc, Processor, Version};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Machine {
    pub distribution: Distribution,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distribution_version: Option<Version>,
    pub processor: Processor,
    pub libc: Libc,
    pub kind: Kind,
    /// Of the Mac app that this program is a part of, whose releases it comes with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_version: Option<Version>,
}

impl Machine {
    /// Its name and its zone are in `seen` too, and stay there. `is_virtual`: as far as
    /// anything says.
    pub fn of(seen: &MachineObservation, libc: &str, is_virtual: Option<bool>) -> Self {
        let system = seen.os.as_deref().unwrap_or_default();
        let (name, version) = system.split_once(' ').unwrap_or((system, ""));
        let word = |word: &Option<String>| word.clone().unwrap_or_default();
        Self {
            distribution: Distribution::of(name),
            distribution_version: Version::read(version),
            processor: Processor::of(&word(&seen.arch)),
            libc: Libc::of(libc),
            kind: Kind::of(match (word(&seen.kind).as_str(), is_virtual) {
                ("linux", Some(true)) => "vm",
                ("linux", Some(false)) => "metal",
                (kind, _) => kind,
            }),
            app_version: None,
        }
    }

    /// What the two services call it.
    pub fn system(&self) -> &'static str {
        match self.distribution.word() {
            "macos" => "macOS",
            _ => "Linux",
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::a_machine;

    #[test]
    fn a_machine_is_what_many_others_are_too() {
        let machine = serde_json::to_value(a_machine()).unwrap();
        let expected = serde_json::json!({
            "distribution": "debian",
            "distribution_version": "13",
            "processor": "arm64",
            "libc": "glibc",
            "kind": "vm",
        });
        assert_eq!(machine, expected);
    }
}
