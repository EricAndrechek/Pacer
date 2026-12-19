# What the daemon asks servers for

Two things are known only to a server: how full the limits of a login are that nobody works
with here, and new prices. The daemon asks for both. **No command does** (but `pacer
update`), so without a daemon limits are what sessions say and prices what Pacer came with.

What it tells us of its own accord (crashes, and how Pacer is used) is something else, with
switches of its own: [reports](reports.md).

`pacer online` says how things stand, and `pacer online limits off` or `prices off` turns one
off, also while the daemon runs (`online.limits`, `online.prices`: settings of this
computer). A build without the feature `online` has no network code at all; the feature adds
what the [build sizes](#sizes) below say.

## Logins

Read from files, and **never renewed, changed, stored or shown**. Renewing one would sign
Claude Code out. The token is in memory only, in a type that cannot be printed, copied or
serialized (`Secret`), and goes to `api.anthropic.com` and nowhere else: no redirect is
followed with it.

| Where | Read |
| --- | --- |
| `.credentials.json` in Claude Code's folder (`CLAUDE_CONFIG_DIR`, else `~/.config/claude` and `~/.claude`) | yes |
| claude-swap's copies for its other accounts (`$XDG_DATA_HOME/claude-swap`, `~/.claude-swap-backup`) | yes, with its list, its log of switches and what it heard itself |
| `.credentials.json.sealed`, a keyring, the Mac's keychain | no. Said once in the log |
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

## How often

The rules are the Mac's ([`docs/oauth-usage-endpoint.md`](../../docs/oauth-usage-endpoint.md)):
each token once in five minutes at most, also across restarts (`limits-asked.json` in the
data folder); ten minutes when nobody worked for a quarter of an hour; after a refusal five
minutes, then twice as long each time, up to an hour, and up to six where an organization
forbids it. claude-swap's own questions count like ours. A time in that file, or in
claude-swap's, that lies ahead is from a clock that was wrong: it is set to now once, and
kept, so nobody waits longer than the rule says. Different from the Mac:

- Idle means idle for every account. The Mac goes on asking quickly about those not in use.
- With no connection it tries again after five minutes each time. Nobody was bothered, and a
  laptop is back any minute.
- A token that another program asks with all the time and without any answer gets its turn
  after twenty minutes. On the Mac it can wait for ever.

## Prices

`https://pacer.andrechek.com/price-history.json`, or the same file on GitHub when the site
does not answer, every six hours. It takes the place of the last one (`prices.json` in the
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
