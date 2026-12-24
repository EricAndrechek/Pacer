# What the daemon asks servers for

Two things are known only to a server: how full the limits of a login are that nobody works
with here, and new prices. The daemon asks for both. **No command does** (but `pacer
update`), so without a daemon limits are what sessions say and prices what Pacer came with.

What it tells us of its own accord (crashes, and how Pacer is used) is something else, with
switches of its own: [reports](reports.md).

`pacer online` says how things stand, and `pacer online limits off` or `prices off` turns one
off, also while the daemon runs (`online.limits`, `online.prices`: settings of this
computer). On a Mac there is a third, `keychain`, which is off until it is turned on
([below](#the-keychain-of-a-mac)). A build without the feature `online` has no network code at all; the feature adds
what the [build sizes](#sizes) below say.

## Logins

Read from files, or a Mac's keychain, and **never renewed, changed, stored or shown**. Renewing one would sign
Claude Code out. The token is in memory only, in a type that cannot be printed, copied or
serialized (`Secret`), and goes to `api.anthropic.com` and nowhere else: no redirect is
followed with it.

| Where | Read |
| --- | --- |
| `.credentials.json` in Claude Code's folder (`CLAUDE_CONFIG_DIR`, else `~/.config/claude` and `~/.claude`) | yes |
| claude-swap's copies for its other accounts (`$XDG_DATA_HOME/claude-swap`, `~/.claude-swap-backup`) | yes, with its list, its log of switches and what it heard itself |
| Claude Code's item in a Mac's keychain | with `pacer online keychain on`. It counts, and not the file, unless there is none |
| `.credentials.json.sealed`, a keyring | no. Said once in the log |
| a token in `CLAUDE_CODE_OAUTH_TOKEN`, or a login for requests only | never asked with: the server refuses it |

**What came of the last question** with each login is in `limits-asked.json` as one word of a
closed list (`answered`, `no_network`, `refused`, `too_often`, `signed_out`, `not_understood`)
and when. `pacer online` says it, and `pacer doctor` where nothing came of it. Never what a
server said or an address: a proxy's can have a password in it, and doctor's text is pasted
into issues. With `no_network` both say that a proxy has to be set where `pacer setup` runs.

One that ended, or that the server does not accept any more, is left alone until its file
changes. Files are looked at every five seconds.

**With `limits off` Claude Code's logins are not read,** by the daemon or by a command.
claude-swap's list and log are, as they say when it switched.

**Whose a login is** the answer says (`anthropic-organization-id`), or claude-swap's list.
It is stored as a link from a moment on, with the plan and the organization's name, so what a
session used before a switch stays with the account of then.

**Work is never counted as somebody's who may not have done it.** Who signed in can be heard
late or never: the server refuses, there is no network, limits are off, no daemon runs. So
what was seen at the last look is kept in `limits-asked.json`: a piece of the hash of the
token, until when the sign-in lasts (`refreshTokenExpiresAt`), one of the plan and scopes, and
when that was. It is written down when something changes, and every five minutes. Then:

| What a look finds | Whose the work is |
| --- | --- |
| the same token, or one with the same end, plan and scopes: renewed | the same one's, also for the time nobody looked |
| any other login | nobody's from the last look until its file came, then its own. Its name goes there when it is heard, or never |
| no login | nobody's from the last look on |
| limits are off | nobody's from the last look on. When they are on again, as in the other lines |
| claude-swap's log says when it was put there | as the log has it |

The gate uses the same marks to tell whether a run that was resumed has another login than the
session had before ([gate](gate.md#where-the-core-differs)).

A file's date counts where it can be right: after the last look and not after now. Else it is
now that the login came. Where now is earlier than the last look was, either clock can be the
wrong one, and a new login gets no name until the server's answer shows the same time
(`Date`), or that time has come.

### The keychain of a Mac

**Off until somebody turns it on** (`pacer online keychain on`, `online.keychain`). The Mac app
asks the same server with the same token, and the server refuses one for half an hour that is asked
with more than once in about five minutes. On another system nothing is said of it.

- **Through `/usr/bin/security` only,** as the Mac app does (`KeychainOAuth.swift` says why): the
  system's own interface would bring up a dialog about us, also where somebody said "always" before.
  It gets five seconds, and no argument of it is secret.
- **Read when it is another.** Every five seconds the daemon looks at the date of
  `login.keychain-db`, which starts no program. If that is another, it asks for the item's date
  (`mdat`), and only if that is another too for what is in it (`-w`). The date is that of the login.
  It has no parts of a second, so an item that was read in the very second in which it was written is
  read once more.
- **Not again after a no** (status 51 or 128), until the daemon starts again.
- **Again when it was too slow,** as on a computer that has no time for it. But a dialog that nobody
  answers looks the same from here. To ask for the date brings up none, so that is done again every
  minute until there is one. What is in the item is read once more after ten minutes, and if that
  gives nothing either, not before the item has another date. So one login brings up two dialogs at
  most. It is the same with every failure that is no answer.
- One that is locked without anybody to ask (status 36) is tried again when the file changes.
- **Until the keychain answers** nobody is asked for limits with that login. Each reason is once in
  the log, and `pacer online` and `pacer doctor` have the last one. The login file does not stand in
  for the item: it can be an old one of somebody else's. Claude Code may have another login meanwhile,
  so the work is nobody's, until it turns out to be the same.
- **Only the daemon reads it.** What it found is in `limits-asked.json` without the token, and
  `pacer online` and `pacer doctor` go by that. The gate asks for the item's date, and only where the
  daemon was given the login, so no command can bring up a dialog.
- **Only of whoever runs it.** The keychain is the account's whatever HOME says, so it is not read
  where HOME is another folder than the account has, as in a test.
- With `CLAUDE_CONFIG_DIR` Claude Code has an item for each text of it, with eight digits of its
  SHA-256 in the name ([`docs/multi-account.md`](../../docs/multi-account.md)). That one is read then,
  if the text has none but ASCII characters.

Tests have a program of their own in the place of `security`: `PACER_TEST_KEYCHAIN`, which a release
does not know.

## How often

The rules are the Mac's ([`docs/oauth-usage-endpoint.md`](../../docs/oauth-usage-endpoint.md)):
each token once in five minutes at most, also across restarts (`limits-asked.json` in the
data folder); after a refusal five minutes, then twice as long each time, up to an hour, and
up to six where an organization forbids it. claude-swap's own questions count like ours. A
time in that file, or in claude-swap's, that lies ahead is from a clock that was wrong: it is
set to now once, and kept, so nobody waits longer than the rule says.

**Several tokens of one account take turns,** evenly: with four, the account is asked every
75 seconds, each token every five minutes. The account's questions are kept that far apart
whatever each token would allow, so tokens that came due together (after a restart, or a
refusal that ended for all of them) are spread out from the next question on. The Mac's
lanes once came due together, seven or eight readings within a minute and then none for
five (#350).

**As often while nobody works here.** Somebody may work on another computer, or wait for a
limit to be reset, and is to hear of that at once. Asking every ten minutes when nobody had
worked for a quarter of an hour, as the Mac did and the core did at first, showed a reset ten
minutes late.

Different from the Mac:

- With no connection it tries again after five minutes each time. Nobody was bothered, and a
  laptop is back any minute.
- A token that another program asks with all the time and without any answer gets its turn
  after twenty minutes. On the Mac it can wait for ever.

## Prices

`https://pacer.andrechek.com/price-history.json`, or the same file on GitHub when the site
does not answer, every six hours, and every hour while something used in the last two days has no
price, as on the day that a model comes out. It takes the place of the last one (`prices.json` in the
data folder) when it is newer, knows every model that had a price, is not dated ahead and can
be read. It counts from the next time something is stored, and only requests to models whose
prices changed are counted again. What is asked says `Pacer/<version>` and nothing else of
this computer: none of the Mac app's `X-Pacer-…` headers, by which the site counts Macs.

That nobody answered is in `prices-trouble.json` until somebody does, and `pacer online` says it.
`pacer usage` says how old the prices are when that can matter: a model has none, or the days
shown are more than a month after the list was checked.

## Sizes

On a Mac with Apple silicon. The program for Linux is 0.3 to 0.4 MB larger:

| Build | Size | Network code |
| --- | --- | --- |
| `--no-default-features` | 6.2 MB | none |
| as it comes (`online`) | 9.1 MB | limits and prices. Nearly all of the 2.9 MB are TLS |
| our releases (`online` and `self-update`) | 9.2 MB | and updates |

`cargo xtask check` proves the column on the right, from what each build is made of.
