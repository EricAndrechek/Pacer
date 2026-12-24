//! Keeps the file that the widgets of the Mac app are drawn from: `core/docs/widget-file.md`.
//! What draws them may open nothing but the files of the app, so it cannot ask at a socket.

use std::io;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use pacer_api::write;

use crate::hub::Hub;

/// It is looked at this often when nothing changes, as somebody may have taken it away.
const AT_LEAST_EVERY: Duration = Duration::from_secs(60 * 60);

/// Writes the file where it belongs, all of it at once, and says whether that was needed: not
/// when the same is in it already, whoever wrote that.
pub type Put = Box<dyn Fn(&[u8]) -> io::Result<bool> + Send>;

/// Writes it now and whenever something in it changed, but not more often than `every`, on a
/// thread of its own, for as long as the process runs.
pub fn keep_widgets(put: Put, every: Duration, hub: &Arc<Hub>) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let thread = thread::Builder::new().name("widgets".to_owned());
    thread.spawn(move || {
        let mut said = None;
        let mut is_first = true;
        while !hub.bell.is_stopping() {
            // Before looking: what comes while it looks is for the next time. The live estimate
            // moves without news.
            let times = hub.times();
            let (news, forecasts) = (times.news, times.forecasts);
            let text = hub.ask(|answers| {
                let mut text = Vec::new();
                // Cannot fail: memory takes all, and no key in it is no text.
                let _ = write(&answers.widgets()?, &mut text);
                Ok(text)
            });
            // Without an answer the log says why, and the file stays as it was.
            if let Ok(text) = text {
                let put = put(&text);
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
