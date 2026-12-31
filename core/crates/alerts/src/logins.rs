//! That an account's login ends within three days, that it ends within one, and that an account
//! was signed out. Each once for each login, which is told by its end: signing in again makes another one.

use pacer_domain::UtcMs;
use pacer_ports::Notice;

use crate::memory::{OfLogin, Stage};
use crate::{DAY_MS, Login, Memory, Say, Wants, words};

/// A login that ended this long ago tells nobody anything, as the logins forget it too.
const KEPT_MS: i64 = 30 * DAY_MS;

/// From this long before its end, a login is told of: somebody who is away over a weekend, or
/// whose Mac is locked for a day, still has time to sign in again.
const AHEAD_MS: i64 = 3 * DAY_MS;

/// From this long before its end, it is told of once more.
const LAST_MS: i64 = DAY_MS;

/// Of every account whose login ends that Pacer knows of: the one in use, those that a switcher
/// parked, and those seen only before. With `alert.login` off nothing is said, and what was said
/// is taken back; turned on, it says where each stands that it did not say yet.
pub fn judge(now: UtcMs, logins: &[Login], wants: &Wants, memory: &mut Memory, say: &mut Say) {
    memory.logins.retain(|it| now.0 - it.ends.0 < KEPT_MS);
    for login in logins {
        let (account, ends) = (&login.end.account, login.end.ends);
        let is_now = stage(login, now);
        let index = memory.logins.iter().position(|it| it.account == *account);
        let index = index.unwrap_or_else(|| {
            memory.logins.push(OfLogin::new(account, ends));
            memory.logins.len() - 1
        });
        let known = &mut memory.logins[index];
        if known.ends != ends {
            // Signed in again, or a later login of it was seen: what was said of the other is
            // not true any more. Of this one nothing was said yet.
            say.withdraw.extend(known.showing.take());
            *known = OfLogin::new(account, ends);
        }
        if !wants.login {
            say.withdraw.extend(known.showing.take());
        } else if is_now > known.told {
            say.withdraw.extend(known.showing.take());
            let notice = notice(login, is_now, now);
            known.showing = Some(notice.id.clone());
            known.told = is_now;
            say.post.push(notice);
        } else if is_now < known.told {
            // A login that was refused answers again: it was not signed out. Told once all the
            // same.
            say.withdraw.extend(known.showing.take());
        }
    }
}

/// When the next of them comes to three days or a day before its end, which nothing in the store
/// says.
pub fn next(logins: &[Login], now: UtcMs) -> Option<UtcMs> {
    let ahead = logins.iter().filter(|it| !it.end.signed_out);
    let ahead = ahead.flat_map(|it| [AHEAD_MS, LAST_MS].map(|ms| UtcMs(it.end.ends.0 - ms)));
    ahead.filter(|at| *at > now).min()
}

fn stage(login: &Login, now: UtcMs) -> Stage {
    let left = login.end.ends.0 - now.0;
    if login.end.signed_out {
        Stage::SignedOut
    } else if left <= LAST_MS {
        Stage::Ending
    } else if left <= AHEAD_MS {
        Stage::Soon
    } else {
        Stage::Far
    }
}

fn notice(login: &Login, stage: Stage, now: UtcMs) -> Notice {
    let Login { end, label, renew } = login;
    let (title, body) = match stage {
        Stage::SignedOut => (format!("Pacer: {label} signed out"), format!("{renew}.")),
        _ if end.ends <= now => (
            format!("Pacer: {label} login ended"),
            format!("Its sessions stop when its last token ends. {renew}."),
        ),
        _ => (
            format!("Pacer: {label} login ends {}", words::until(end.ends, now)),
            format!("{renew} before then."),
        ),
    };
    let word = match stage {
        Stage::SignedOut => "signed-out",
        Stage::Soon => "soon",
        _ => "ends",
    };
    Notice {
        id: format!("login/{}/{}/{word}", end.account, end.ends.0),
        title,
        body,
        is_quiet: false,
        mute: None,
    }
}

#[cfg(test)]
mod tests;
