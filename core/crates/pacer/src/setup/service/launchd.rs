//! The service as launchd is told of it: a LaunchAgent of the person's own. Only for a
//! `pacer` that is in no app: one in the Mac app is started by that.

use std::io;
use std::path::{Path, PathBuf};

use pacer_platform_native::Locations;

use super::{LOG_FILE, typed};

/// Nothing of the Mac app's has this name, nor begins with it.
pub const NAME: &str = "com.ericandrechek.pacer.core";

/// The login agent of the Mac app (`Engine/` in the repository), which is the app's alone.
pub const OF_THE_APP: &str = "com.ericandrechek.pacer.engine";

/// By this a file is known to be setup's, and may be written again and taken away.
pub const OURS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- Written by `pacer setup`";

/// What launchd gives to its services.
pub const USUAL_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// What `taskpolicy` ends with when it could not start the program at all.
pub const NO_PROGRAM: i32 = 66;

/// For a person to type.
pub const RESTART: &str = "launchctl kickstart -k gui/$(id -u)/com.ericandrechek.pacer.core";

/// What shows what it said last, for a person to type.
pub fn log_command(here: &Locations) -> String {
    let log = here.data.join(LOG_FILE);
    format!("tail -n 20 {}", typed(&log, &here.home))
}

pub fn place(here: &Locations) -> PathBuf {
    folder(here).join(format!("{NAME}.plist"))
}

/// Where others have things too, so it goes only where setup made it.
pub fn folder(here: &Locations) -> PathBuf {
    here.home.join("Library/LaunchAgents")
}

/// It ends well when its program was replaced, to be started again as the new one: that is
/// why it is always started again. launchd has no way to say what not to try again, and waits
/// ten seconds each time.
///
/// `taskpolicy` becomes the program, with the priority that the Mac app has for the same work.
/// launchd's own word for a low one, `ProcessType` `Background`, keeps it to the slow cores,
/// where on a busy Mac it would hardly run at all, and `Nice` changes next to nothing.
pub fn text(program: &str, environment: &str, log: &str) -> String {
    let (program, log) = (escaped(program), escaped(log));
    format!(
        "\
{OURS}, which writes it again. Its option `remove` takes it away. -->
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
<key>Label</key><string>{NAME}</string>
<key>ProgramArguments</key>
<array>
<string>/usr/sbin/taskpolicy</string><string>-c</string><string>utility</string>
<string>{program}</string><string>daemon</string>
</array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><true/>
<key>ExitTimeOut</key><integer>5</integer>
<key>StandardErrorPath</key><string>{log}</string>
<key>EnvironmentVariables</key>
<dict>
{environment}</dict>
</dict>
</plist>
"
    )
}

/// The line for a variable: this, its value as [`escaped`], and [`END`].
pub fn start(name: &str) -> String {
    format!("<key>{name}</key><string>")
}

pub const END: &str = "</string>";

pub fn escaped(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The other way, for what [`escaped`] wrote.
#[allow(clippy::unnecessary_wraps)] // a unit of systemd's can be cut off
pub fn plain(escaped: &str) -> Option<String> {
    let value = escaped.replace("&lt;", "<").replace("&gt;", ">");
    Some(value.replace("&amp;", "&"))
}

/// Nothing to do: at the next login launchd looks for itself what is in that folder.
#[allow(clippy::unnecessary_wraps)] // for systemd there is something to do
pub fn link(_unit: &Path) -> io::Result<()> {
    Ok(())
}

pub fn is_linked(_unit: &Path) -> bool {
    true
}

pub fn remove(unit: &Path) -> io::Result<()> {
    super::remove_if_there(unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_says_what_the_daemon_needs() {
        let environment = "<key>TZ</key><string>UTC</string>\n";
        let text = text(
            "/Users/sam/a & b/pacer",
            environment,
            "/Users/sam/<x>/daemon.log",
        );
        assert!(text.starts_with(OURS));
        for part in [
            "<key>Label</key><string>com.ericandrechek.pacer.core</string>\n",
            "<string>/usr/sbin/taskpolicy</string><string>-c</string><string>utility</string>\n\
             <string>/Users/sam/a &amp; b/pacer</string><string>daemon</string>\n",
            "<key>RunAtLoad</key><true/>\n<key>KeepAlive</key><true/>\n",
            "<key>ExitTimeOut</key><integer>5</integer>\n",
            "<key>StandardErrorPath</key><string>/Users/sam/&lt;x&gt;/daemon.log</string>\n",
            "<dict>\n<key>TZ</key><string>UTC</string>\n</dict>\n</dict>\n</plist>\n",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        // Two dashes end a comment before its end.
        let comment = text.split("-->").next().unwrap_or_default();
        assert!(!comment.replacen("<!--", "", 1).contains("--"), "{comment}");
    }

    #[test]
    fn a_value_comes_back() {
        for value in ["a & b <c> &lt; &amp;lt;", "\"'\\%$", "ü"] {
            assert_eq!(plain(&escaped(value)).as_deref(), Some(value));
        }
    }
}
