//! Keeps the file that the widgets of the Mac app are drawn from: `core/docs/widget-file.md`.
//! What draws them may open nothing but the files of the app, so it cannot ask at a socket.

use std::io;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use pacer_api::{Widgets, write};

use crate::hub::Hub;

/// It is looked at this often when nothing changes, as somebody may have taken it away.
const AT_LEAST_EVERY: Duration = Duration::from_secs(60 * 60);

/// An estimate that is written to stop this soon, and stands for longer, is written again: the
/// app has a widget drawn again a minute after the last time at the soonest.
const SOON: Duration = Duration::from_secs(2 * 60);

/// Writes the file where it belongs, all of it at once, and says whether that was needed: not
/// when the same is in it already, whoever wrote that.
pub type Put = Box<dyn Fn(&[u8]) -> io::Result<bool> + Send>;

/// Writes it now and whenever a widget would show something else ([`Widgets::shows_other_than`]),
/// but not more often than `every`, on a thread of its own, for as long as the process runs.
/// Every time it is written the app has widgets drawn again, and the system lets it do that some
/// dozens of times a day.
pub fn keep_widgets(put: Put, every: Duration, hub: &Arc<Hub>) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let thread = thread::Builder::new().name("widgets".to_owned());
    thread.spawn(move || {
        let mut said = None;
        let mut is_first = true;
        // What is in the file, as far as this knows.
        let mut written: Option<(Widgets, Vec<u8>)> = None;
        let soon = i64::try_from((SOON + every).as_millis()).unwrap_or(i64::MAX);
        while !hub.bell.is_stopping() {
            // Before looking: what comes while it looks is for the next time. The live estimate
            // moves without news.
            let times = hub.times();
            let (news, forecasts) = (times.news, times.forecasts);
            let asked = hub.ask(|answers| Ok((answers.widgets()?, answers.now)));
            // Without an answer the log says why, and the file stays as it was.
            if let Ok((widgets, now)) = asked {
                let is_other = written
                    .as_ref()
                    .is_none_or(|(was, _)| widgets.shows_other_than(was, now, soon));
                if is_other {
                    let mut text = Vec::new();
                    // Cannot fail: memory takes all, and no key in it is no text.
                    let _ = write(&widgets, &mut text);
                    written = Some((widgets, text));
                }
                // What was written last, when nothing shows otherwise: it is put again where
                // somebody took it away, or where it could not be put.
                let text = written.as_ref().map_or(&[][..], |(_, text)| text);
                let put = put(text);
                // What was written before this daemon began is news to whoever listens to it.
                if matches!(put, Ok(is_new) if is_new || is_first) {
                    hub.widgets_changed();
                    is_first = false;
                }
                let error = put.err().map(|error| error.to_string());
                if let Some(error) = error.as_ref().filter(|_| error != said) {
                    hub.say(&format!("The widgets' file cannot be written: {error}."));
                }
                said = error;
            }
            hub.bell.pause(every);
            hub.wait_while(AT_LEAST_EVERY, |now| {
                now.news == news && now.forecasts == forecasts
            });
        }
    })?;
    Ok(())
}
