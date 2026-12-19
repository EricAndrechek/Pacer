//! What this computer is like: what it is called and what runs on it.
//!
//! All from files that say it to everybody the same. What a shell or a service has in its
//! environment, `TZ` or a container's mark, would make two processes on one machine look
//! like two machines. No file that names the hardware is read.

use std::fs;
use std::path::{Path, PathBuf};

use pacer_domain::{Extras, MachineObservation, ProviderId, UtcMs, WriterId};
use pacer_ports::Host;

pub struct ThisHost {
    /// The version of Pacer that looks.
    pacer: String,
    root: PathBuf,
}

impl ThisHost {
    pub fn new(pacer: &str) -> Self {
        Self {
            pacer: pacer.to_owned(),
            root: "/".into(),
        }
    }

    fn read(&self, file: &str) -> Option<String> {
        fs::read_to_string(self.root.join(file)).ok()
    }

    fn has(&self, file: &str) -> bool {
        self.root.join(file).exists()
    }

    fn mac(&self) -> System {
        // Not the host name: it can be another in every network.
        let names = self.read("Library/Preferences/SystemConfiguration/preferences.plist");
        let about = self.read("System/Library/CoreServices/SystemVersion.plist");
        System {
            name: names.and_then(|names| in_plist(&names, "ComputerName")),
            os: about
                .and_then(|about| in_plist(&about, "ProductVersion"))
                .map(|version| named("macos", &version)),
            kind: "mac",
        }
    }

    fn linux(&self) -> System {
        let about = self.read("etc/os-release");
        let about = about.or_else(|| self.read("usr/lib/os-release"));
        let field = |name: &str| {
            let mut lines = about.as_deref()?.lines();
            let value = lines.find_map(|line| line.strip_prefix(name)?.strip_prefix('='))?;
            Some(value.trim().trim_matches(['"', '\'']).to_owned())
        };
        let id = field("ID").unwrap_or_else(|| "linux".to_owned());
        let version = field("VERSION_ID").unwrap_or_default();

        let name = self.read("proc/sys/kernel/hostname");
        let name = name.map(|name| name.trim().to_owned());
        let kernel = self.read("proc/sys/kernel/osrelease").unwrap_or_default();
        let marks = [
            ".dockerenv",
            "run/.containerenv",
            "run/systemd/container",
            "run/secrets/kubernetes.io",
        ];
        System {
            name: name.filter(|name| !name.is_empty()),
            os: Some(named(&id, &version)),
            // A container on WSL has its kernel.
            kind: if marks.iter().any(|mark| self.has(mark)) {
                "container"
            } else if kernel.to_lowercase().contains("microsoft") {
                "wsl"
            } else {
                "linux"
            },
        }
    }

    /// The zone's name in the zone database, which is not its offset: that changes twice a
    /// year without anybody travelling.
    fn zone(&self) -> Option<String> {
        let link = fs::read_link(self.root.join("etc/localtime")).ok();
        let link = link.as_deref().and_then(Path::to_str);
        let zone = link.and_then(|link| Some(link.split_once("zoneinfo/")?.1.to_owned()));
        let zone = zone.or_else(|| Some(self.read("etc/timezone")?.trim().to_owned()));
        zone.filter(|zone| !zone.is_empty())
    }
}

struct System {
    name: Option<String>,
    os: Option<String>,
    kind: &'static str,
}

impl Host for ThisHost {
    fn look(&self, writer: &WriterId, at: UtcMs) -> MachineObservation {
        let system = if cfg!(target_os = "macos") {
            self.mac()
        } else {
            self.linux()
        };
        MachineObservation {
            provider: ProviderId::new("pacer"),
            writer: writer.clone(),
            at,
            name: system.name,
            os: system.os,
            arch: Some(match std::env::consts::ARCH {
                "aarch64" => "arm64".to_owned(),
                arch => arch.to_owned(),
            }),
            kind: Some(system.kind.to_owned()),
            pacer: Some(self.pacer.clone()),
            zone: self.zone(),
            store: None,
            extras: Extras::default(),
        }
    }
}

/// `macos 26`: what comes after the major version is not worth a new record.
fn named(system: &str, version: &str) -> String {
    let major = version.split('.').next().unwrap_or_default();
    format!("{system} {major}").trim().to_owned()
}

/// The text of `key` in a property list, as the system writes its own: one line for the
/// key and one for the value.
fn in_plist(plist: &str, key: &str) -> Option<String> {
    let (_, after) = plist.split_once(&format!("<key>{key}</key>"))?;
    let (text, _) = after
        .trim_start()
        .strip_prefix("<string>")?
        .split_once("</string>")?;
    let text = text.replace("&lt;", "<").replace("&gt;", ">");
    let text = text.replace("&quot;", "\"").replace("&apos;", "'");
    Some(text.replace("&amp;", "&")).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk with these files on it.
    struct Disk(ThisHost);

    impl Disk {
        fn with(name: &str, files: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir().join(format!("pacer-{name}-{}", std::process::id()));
            for (file, text) in files {
                let path = root.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            Self(ThisHost {
                pacer: "1.0.0".into(),
                root,
            })
        }
    }

    impl Drop for Disk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }

    fn short(system: System) -> (Option<String>, Option<String>, &'static str) {
        (system.name, system.os, system.kind)
    }

    #[test]
    fn a_mac_is_called_what_its_owner_calls_it() {
        let names = "<dict>\n\t<key>ComputerName</key>\n\t<string>Sam&apos;s &lt;Mac&gt; &amp;amp;\
                     </string>\n\t<key>LocalHostName</key>\n\t<string>Sams-Mac</string></dict>";
        let about = "<key>ProductVersion</key>\n\t<string>26.1.2</string>";
        let disk = Disk::with(
            "mac",
            &[
                (
                    "Library/Preferences/SystemConfiguration/preferences.plist",
                    names,
                ),
                ("System/Library/CoreServices/SystemVersion.plist", about),
            ],
        );
        let expected = (
            Some("Sam's <Mac> &amp;".into()),
            Some("macos 26".into()),
            "mac",
        );
        assert_eq!(short(disk.0.mac()), expected);
        assert_eq!(short(Disk::with("none", &[]).0.mac()), (None, None, "mac"));
    }

    #[test]
    fn a_linux_says_its_distribution_and_whether_it_is_one_inside_another() {
        let name = ("proc/sys/kernel/hostname", "box-1\n");
        let os = (
            "etc/os-release",
            "NAME=\"Acme\"\nVERSION_ID=\"24.04\"\nID=acme\n",
        );
        let wsl = (
            "proc/sys/kernel/osrelease",
            "6.6.87-microsoft-standard-WSL2\n",
        );
        let docker = (".dockerenv", "");
        let is = |files: &[_], kind| {
            let disk = Disk::with(&format!("linux-{kind}"), files);
            let expected = (Some("box-1".into()), Some("acme 24".into()), kind);
            assert_eq!(short(disk.0.linux()), expected);
        };
        is(&[name, os], "linux");
        is(&[name, os, wsl], "wsl");
        is(&[name, os, wsl, docker], "container");
        let rolling = Disk::with("rolling", &[("etc/os-release", "ID=arch\n")]);
        assert_eq!(rolling.0.linux().os.as_deref(), Some("arch"));
    }

    #[cfg(unix)]
    #[test]
    fn the_zone_is_the_one_the_system_is_set_to() {
        let disk = Disk::with("zone", &[("etc/timezone", "Etc/UTC\n")]);
        assert_eq!(disk.0.zone().as_deref(), Some("Etc/UTC"));
        let link = disk.0.root.join("etc/localtime");
        std::os::unix::fs::symlink("/var/db/timezone/zoneinfo/Asia/Tokyo", link).unwrap();
        assert_eq!(disk.0.zone().as_deref(), Some("Asia/Tokyo"));
    }

    /// The computer this is run on, whichever it is.
    #[test]
    fn it_says_the_same_each_time() {
        let host = ThisHost::new("1.0.0");
        let look = host.look(&WriterId::new("w1"), UtcMs(1));
        assert!(look.os.is_some() && look.kind.is_some() && look.arch.is_some());
        assert!(host.look(&WriterId::new("w1"), UtcMs(2)).repeats(&look));
    }
}
